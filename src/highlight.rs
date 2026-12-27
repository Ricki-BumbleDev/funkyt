//! Colors for the code blocks in Markdown: `<span class="hl-keyword">`, with a class for each kind
//! of token, and the project's styles say what they look like.

use std::{ops::Range, sync::LazyLock};

use syntect::{
    parsing::{ParseState, Scope, ScopeStack, SyntaxSet},
    util::LinesWithEndings,
};

use crate::html;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// What the grammars call a token, and the class it gets. Of the scopes around a token the
/// innermost with an entry counts, and of its entries the longest. An empty class ends the search:
/// the code inside a template string isn't a string.
const KINDS: &[(&str, &str)] = &[
    ("comment", "comment"),
    ("punctuation.definition.comment", "comment"),
    ("string", "string"),
    ("punctuation.definition.string", "string"),
    ("constant.character", "string"),
    ("constant", "constant"),
    ("keyword", "keyword"),
    ("keyword.operator", "punctuation"),
    ("keyword.operator.word", "keyword"),
    ("storage", "keyword"),
    ("variable.language", "keyword"),
    ("variable.function", "function"),
    ("entity.name.function", "function"),
    ("support.function", "function"),
    ("support.macro", "function"),
    ("entity.name", "type"),
    ("entity.other.inherited-class", "type"),
    ("support.type", "type"),
    ("support.type.property-name", "attribute"),
    ("support.class", "type"),
    ("entity.name.tag", "tag"),
    ("punctuation.definition.tag", "punctuation"),
    ("entity.other.attribute-name", "attribute"),
    ("punctuation", "punctuation"),
    ("meta.template.expression", ""),
    ("meta.interpolation", ""),
    ("source", ""),
    ("text", ""),
];

static SCOPES: LazyLock<Vec<(Scope, &'static str)>> = LazyLock::new(|| {
    KINDS
        .iter()
        .map(|&(scope, class)| (Scope::new(scope).expect("a valid scope"), class))
        .collect()
});

/// The code as HTML, or nothing if there is no grammar for the language.
pub fn highlight(code: &str, language: &str) -> Option<String> {
    let syntax = SYNTAXES.find_syntax_by_token(language)?;
    let mut state = ParseState::new(syntax);
    let mut scopes = ScopeStack::new();
    let mut tokens: Vec<(&'static str, Range<usize>)> = Vec::new();
    let mut start = 0;
    for line in LinesWithEndings::from(code) {
        let mut from = start;
        for (at, change) in state.parse_line(line, &SYNTAXES).ok()? {
            push(&mut tokens, code, class(&scopes), from..start + at);
            scopes.apply(&change).ok()?;
            from = start + at;
        }
        start += line.len();
        push(&mut tokens, code, class(&scopes), from..start);
    }

    let mut out = String::new();
    for (class, range) in tokens {
        if class.is_empty() {
            html::escape(&code[range], &mut out);
        } else {
            out.push_str("<span class=\"hl-");
            out.push_str(class);
            out.push_str("\">");
            html::escape(&code[range], &mut out);
            out.push_str("</span>");
        }
    }
    Some(out)
}

/// Adds a token, to the one before it if they look the same.
fn push(
    tokens: &mut Vec<(&'static str, Range<usize>)>,
    code: &str,
    class: &'static str,
    range: Range<usize>,
) {
    if range.is_empty() {
        return;
    }
    let blank = code[range.clone()].trim().is_empty();
    match tokens.last_mut() {
        Some((last, before)) if blank || *last == class => before.end = range.end,
        _ => tokens.push((if blank { "" } else { class }, range)),
    }
}

fn class(scopes: &ScopeStack) -> &'static str {
    scopes
        .as_slice()
        .iter()
        .rev()
        .find_map(|&scope| {
            SCOPES
                .iter()
                .filter(|(kind, _)| kind.is_prefix_of(scope))
                .max_by_key(|(kind, _)| kind.len())
        })
        .map_or("", |&(_, class)| class)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_get_a_class_for_their_kind() {
        assert_eq!(
            highlight("let a = \"<b>\"; // c\n", "rust").unwrap(),
            "<span class=\"hl-keyword\">let</span> a <span class=\"hl-punctuation\">= </span>\
             <span class=\"hl-string\">&quot;&lt;b&gt;&quot;</span>\
             <span class=\"hl-punctuation\">; </span><span class=\"hl-comment\">// c\n</span>"
        );
    }

    #[test]
    fn the_code_inside_a_template_string_is_no_string() {
        let html = highlight("const a = `x ${name} y`;", "ts").unwrap();
        assert!(html.contains("name"), "{html}");
        assert!(!html.contains("hl-string\">name"), "{html}");
    }

    #[test]
    fn the_text_stays_the_same_and_an_unknown_language_is_left_alone() {
        for (language, code) in [
            (
                "tsx",
                "const A = ({ b }: P) => <p className=\"x\">{b && `ü ${b}`} & c</p>;\n\n// d\n",
            ),
            ("html", "<a href=\"/x\">&amp;</a>\n<!-- a\nb -->\n"),
            ("sh", "echo 'A=b' > .env\n"),
        ] {
            let html = highlight(code, language).unwrap();
            let mut text = String::new();
            let mut tag = false;
            for char in html.chars() {
                match char {
                    '<' => tag = true,
                    '>' => tag = false,
                    char if !tag => text.push(char),
                    _ => {}
                }
            }
            assert_eq!(html::unescape(&text), code);
        }
        assert_eq!(highlight("a", "klingon"), None);
    }
}
