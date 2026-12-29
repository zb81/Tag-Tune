//! Simplified / Traditional Chinese conversion backed by OpenCC.
//!
//! The app converts metadata and Traditional-Chinese interface text with the OpenCC `s2t` / `t2s`
//! rulesets bundled by `ferrous-opencc` (a pure-Rust OpenCC implementation). Latin and other
//! non-Chinese text pass through unchanged.

use std::sync::LazyLock;

use ferrous_opencc::{OpenCC, config::BuiltinConfig};

/// OpenCC `t2s` converter: Traditional Chinese → Simplified Chinese.
static TO_SIMPLIFIED: LazyLock<OpenCC> = LazyLock::new(|| {
    OpenCC::from_config(BuiltinConfig::T2s).expect("built-in OpenCC t2s configuration")
});

/// OpenCC `s2t` converter: Simplified Chinese → Traditional Chinese.
static TO_TRADITIONAL: LazyLock<OpenCC> = LazyLock::new(|| {
    OpenCC::from_config(BuiltinConfig::S2t).expect("built-in OpenCC s2t configuration")
});

/// Target script for Chinese text conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChineseVariant {
    Simplified,
    Traditional,
}

impl ChineseVariant {
    /// Converts `text` to this script using OpenCC. Text without Chinese characters (for example
    /// English names or Japanese kana) is returned unchanged.
    pub fn convert(self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        match self {
            Self::Simplified => TO_SIMPLIFIED.convert(text),
            Self::Traditional => TO_TRADITIONAL.convert(text),
        }
    }
}

/// Converts `text` to Traditional Chinese using OpenCC.
pub fn to_traditional(text: &str) -> String {
    ChineseVariant::Traditional.convert(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_chinese_with_opencc_and_leaves_latin_untouched() {
        assert_eq!(
            ChineseVariant::Simplified.convert("周杰倫 - 龍捲風"),
            "周杰伦 - 龙卷风"
        );
        assert_eq!(
            ChineseVariant::Traditional.convert("周杰伦 - 龙卷风"),
            "周杰倫 - 龍捲風"
        );
        assert_eq!(ChineseVariant::Traditional.convert("叶惠美"), "葉惠美");
        assert_eq!(
            ChineseVariant::Traditional.convert("网易云音乐"),
            "網易雲音樂"
        );
        assert_eq!(ChineseVariant::Traditional.convert("设置"), "設置");
        assert_eq!(ChineseVariant::Traditional.convert("注释"), "註釋");
        assert_eq!(ChineseVariant::Simplified.convert("設置"), "设置");
        assert_eq!(
            ChineseVariant::Simplified.convert("網易雲音樂"),
            "网易云音乐"
        );

        // Latin-only text (and mixed text's Latin parts) is not translated or transliterated.
        assert_eq!(
            ChineseVariant::Simplified.convert("Lemon (feat. Kenshi Yonezu)"),
            "Lemon (feat. Kenshi Yonezu)"
        );
        assert_eq!(
            ChineseVariant::Traditional.convert("Lemon (feat. Kenshi Yonezu)"),
            "Lemon (feat. Kenshi Yonezu)"
        );
        assert_eq!(
            ChineseVariant::Traditional.convert("龙卷风 (Tornado)"),
            "龍捲風 (Tornado)"
        );
        assert_eq!(ChineseVariant::Traditional.convert(""), "");
    }
}
