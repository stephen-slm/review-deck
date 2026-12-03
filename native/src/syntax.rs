//! Syntax highlighting with one parse shared by every theme, adapted from Peeker.

use std::ops::Range;
use std::sync::LazyLock;

use syntect::{
    highlighting::{
        Color, HighlightState, Highlighter, RangedHighlightIterator, StyleModifier, Theme,
        ThemeItem, ThemeSettings,
    },
    parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet},
};

use crate::theme::{ColorTheme, ayu, light, nord};

/// Pathological generated lines stay responsive as plain text.
const MAX_LINE_BYTES: usize = 16_384;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static NORD: LazyLock<Theme> = LazyLock::new(|| {
    semantic_theme(
        "GitButler Nord",
        nord::FOREGROUND,
        nord::BACKGROUND,
        [
            nord::COMMENT,
            nord::ADDED,
            nord::ACCENT,
            nord::KEYWORD,
            nord::FUNCTION,
            nord::TYPE,
            nord::TAG,
        ],
    )
});
static LIGHT: LazyLock<Theme> = LazyLock::new(|| {
    semantic_theme(
        "GitButler Light",
        light::FOREGROUND,
        light::BACKGROUND,
        [
            light::COMMENT,
            light::STRING,
            light::CONSTANT,
            light::KEYWORD,
            light::FUNCTION,
            light::TYPE,
            light::TAG,
        ],
    )
});
static AYU: LazyLock<Theme> = LazyLock::new(|| {
    semantic_theme(
        "Ayu",
        ayu::FOREGROUND,
        ayu::BACKGROUND,
        [
            ayu::COMMENT,
            ayu::ADDED,
            ayu::CONSTANT,
            ayu::KEYWORD,
            ayu::FUNCTION,
            ayu::TYPE,
            ayu::REMOVED,
        ],
    )
});

fn semantic_theme(name: &str, foreground: u32, background: u32, tokens: [u32; 7]) -> Theme {
    let [comment, string, constant, keyword, function, type_name, tag] = tokens;
    Theme {
        name: Some(name.into()),
        settings: ThemeSettings {
            foreground: Some(color(foreground)),
            background: Some(color(background)),
            ..Default::default()
        },
        scopes: [
            ("comment", comment),
            ("string", string),
            ("constant, variable.language", constant),
            ("keyword, storage", keyword),
            (
                "entity.name.function, support.function, variable.function",
                function,
            ),
            (
                "entity.name.type, entity.name.class, support.type, support.class, storage.type",
                type_name,
            ),
            ("storage.type.function, storage.type.class", keyword),
            ("entity.name.tag", tag),
        ]
        .into_iter()
        .map(|(scope, foreground)| ThemeItem {
            scope: scope.parse().expect("valid built-in syntax selector"),
            style: StyleModifier {
                foreground: Some(color(foreground)),
                ..Default::default()
            },
        })
        .collect(),
        ..Default::default()
    }
}

fn color(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes();
    Color { r, g, b, a: 255 }
}

/// A coloured byte range of one line, with its colour in every theme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub dark: u32,
    pub ayu: u32,
    pub light: u32,
}

impl Span {
    pub fn color(&self, theme: ColorTheme) -> u32 {
        match theme {
            ColorTheme::Nord => self.dark,
            ColorTheme::Ayu => self.ayu,
            ColorTheme::Light => self.light,
        }
    }
}

/// Finds a syntax from a fence language ("rust", "ts") or a file path ("src/main.go").
pub fn syntax_for(hint: &str) -> &'static SyntaxReference {
    let hint = hint.trim();
    let extension = hint.rsplit('.').next().unwrap_or(hint);
    let alias = match extension.to_ascii_lowercase().as_str() {
        "ts" | "tsx" | "jsx" | "typescript" | "javascript" | "mjs" | "cjs" => Some("js"),
        "shell" | "bash" | "zsh" | "console" => Some("sh"),
        "golang" => Some("go"),
        "yml" => Some("yaml"),
        _ => None,
    };
    SYNTAXES
        .find_syntax_by_token(hint)
        .or_else(|| SYNTAXES.find_syntax_by_extension(extension))
        .or_else(|| alias.and_then(|alias| SYNTAXES.find_syntax_by_extension(alias)))
        .unwrap_or_else(|| SYNTAXES.find_syntax_plain_text())
}

/// Highlights consecutive `lines` (without newlines), returning spans per line.
pub fn highlight_lines<'a>(hint: &str, lines: impl IntoIterator<Item = &'a str>) -> Vec<Vec<Span>> {
    let syntax = syntax_for(hint);
    let dark = Highlighter::new(&NORD);
    let ayu = Highlighter::new(&AYU);
    let light = Highlighter::new(&LIGHT);
    let mut parser = ParseState::new(syntax);
    let mut dark_state = HighlightState::new(&dark, ScopeStack::new());
    let mut ayu_state = HighlightState::new(&ayu, ScopeStack::new());
    let mut light_state = HighlightState::new(&light, ScopeStack::new());
    lines
        .into_iter()
        .map(|line| {
            let source = format!("{line}\n");
            if source.len() > MAX_LINE_BYTES {
                return Vec::new();
            }
            let Ok(ops) = parser.parse_line(&source, &SYNTAXES) else {
                return Vec::new();
            };
            // All themes share syntax operations and token boundaries: parse once, pair colours.
            let dark_runs = RangedHighlightIterator::new(&mut dark_state, &ops, &source, &dark);
            let light_runs = RangedHighlightIterator::new(&mut light_state, &ops, &source, &light);
            let ayu_runs = RangedHighlightIterator::new(&mut ayu_state, &ops, &source, &ayu);
            dark_runs
                .zip(light_runs)
                .zip(ayu_runs)
                .filter_map(|(((dark, _, range), (light, _, _)), (ayu, _, _))| {
                    let end = range.end.min(line.len());
                    (range.start < end).then_some(Span {
                        range: range.start..end,
                        dark: rgb(dark.foreground),
                        ayu: rgb(ayu.foreground),
                        light: rgb(light.foreground),
                    })
                })
                .collect()
        })
        .collect()
}

fn rgb(color: Color) -> u32 {
    ((color.r as u32) << 16) | ((color.g as u32) << 8) | color.b as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_syntax_uses_semantic_colors_in_all_themes() {
        let highlighted = highlight_lines(
            "go",
            ["package main", "var message = \"hello\"", "// note"],
        );
        for (line, offset, dark, ayu, light) in [
            (0, 0, nord::KEYWORD, ayu::KEYWORD, light::KEYWORD),
            (1, 15, nord::ADDED, ayu::ADDED, light::STRING),
            (2, 3, nord::COMMENT, ayu::COMMENT, light::COMMENT),
        ] {
            let span = highlighted[line]
                .iter()
                .find(|span| span.range.contains(&offset))
                .unwrap();
            assert_eq!(span.dark, dark, "dark line {line}, byte {offset}");
            assert_eq!(span.ayu, ayu, "ayu line {line}, byte {offset}");
            assert_eq!(span.light, light, "light line {line}, byte {offset}");
        }
    }

    #[test]
    fn fence_languages_and_paths_resolve() {
        assert_eq!(syntax_for("rust").name, "Rust");
        assert_eq!(syntax_for("src/main.go").name, "Go");
        assert_eq!(syntax_for("tsx").name, "JavaScript");
        assert_eq!(syntax_for("no-such-lang").name, "Plain Text");
    }
}
