//! What funkyt does with the HTML templates render: escaping, whitespace and reading attributes.

/// Escapes text for HTML, in text and in double-quoted attributes.
pub fn escape(text: &str, out: &mut String) {
    for char in text.chars() {
        match char {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(char),
        }
    }
}

pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escape(text, &mut out);
    out
}

pub fn unescape(html: &str) -> String {
    html.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

const RAW: [&str; 4] = ["script", "style", "pre", "textarea"];

/// Removes the whitespace that only lays out a template, the way JSX does: in text between tags,
/// whitespace that includes a line break goes, and the lines around it are joined by a space.
/// Whitespace within a line stays. `<pre>`, `<textarea>`, `<script>` and `<style>` keep theirs.
pub fn collapse_whitespace(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            push_text(rest, &mut out);
            break;
        };
        push_text(&rest[..at], &mut out);
        rest = &rest[at..];

        if let Some(comment) = rest.strip_prefix("<!--") {
            let end = comment.find("-->").map_or(rest.len(), |end| end + 7);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let end = tag_end(rest);
        let tag = &rest[..end];
        out.push_str(tag);
        rest = &rest[end..];

        let name = tag_name(tag);
        if !tag.starts_with("</")
            && let Some(raw) = RAW.iter().find(|raw| name.eq_ignore_ascii_case(raw))
        {
            let close = find_close(rest, raw).unwrap_or(rest.len());
            out.push_str(&rest[..close]);
            rest = &rest[close..];
        }
    }
    out
}

fn push_text(text: &str, out: &mut String) {
    if !text.contains('\n') {
        out.push_str(text);
        return;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len() - 1;
    let mut first = true;
    for (index, line) in lines.iter().enumerate() {
        let line = if index > 0 { line.trim_start() } else { line };
        let line = if index < last { line.trim_end() } else { line };
        if line.is_empty() {
            continue;
        }
        if !first {
            out.push(' ');
        }
        out.push_str(line);
        first = false;
    }
}

/// Where the tag at the start of `html` ends, past its `>`, skipping quoted attribute values.
fn tag_end(html: &str) -> usize {
    let mut quote = None;
    for (at, char) in html.char_indices().skip(1) {
        match (quote, char) {
            (None, '"' | '\'') => quote = Some(char),
            (Some(open), _) if open == char => quote = None,
            (None, '>') => return at + 1,
            _ => {}
        }
    }
    html.len()
}

fn tag_name(tag: &str) -> &str {
    let name = tag.trim_start_matches('<').trim_start_matches('/');
    let end = name
        .find(|char: char| char.is_whitespace() || char == '>' || char == '/')
        .unwrap_or(name.len());
    &name[..end]
}

fn find_close(html: &str, name: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    lower.find(&format!("</{name}"))
}

/// The values of every `name` attribute in the HTML, as written, in double quotes.
pub fn attributes<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let start = format!(r#" {name}=""#);
    html.match_indices(&start)
        .filter_map(|(at, _)| {
            let value = &html[at + start.len()..];
            value.find('"').map(|end| &value[..end])
        })
        .collect()
}

/// The start tags of every element with the name.
pub fn tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    html.match_indices('<')
        .map(|(at, _)| &html[at..])
        .filter(|rest| !rest.starts_with("</") && tag_name(rest).eq_ignore_ascii_case(name))
        .map(|rest| &rest[..tag_end(rest)])
        .collect()
}

/// The element with the id, from its start tag to its end tag.
pub fn element<'a>(html: &'a str, id: &str) -> Option<&'a str> {
    let id = html.find(&format!(r#" id="{}""#, escaped(id)))?;
    let html = &html[html[..id].rfind('<')?..];
    let name = tag_name(html);
    let mut depth = 0;
    let mut at = 0;
    while let Some(next) = html[at..].find('<') {
        at += next;
        let rest = &html[at..];
        if tag_name(rest).eq_ignore_ascii_case(name) {
            depth += if rest.starts_with("</") { -1 } else { 1 };
        }
        at += tag_end(rest);
        if depth == 0 {
            return Some(&html[..at]);
        }
    }
    None
}

/// The text between the first `start` and the `end` after it.
pub fn between<'a>(html: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = html.find(start)? + start.len();
    let to = from + html[from..].find(end)?;
    Some(&html[from..to])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_whitespace_goes_and_spaces_within_a_line_stay() {
        let html = "<!DOCTYPE html>\n<html>\n  <body>\n    <p>\n      Hello\n      <b>you</b> and\n      me\n    </p>\n    <span>a</span> <span>b</span>\n  </body>\n</html>\n";
        assert_eq!(
            collapse_whitespace(html),
            "<!DOCTYPE html><html><body><p>Hello<b>you</b> and me</p><span>a</span> <span>b</span></body></html>"
        );
    }

    #[test]
    fn raw_elements_and_attributes_keep_their_whitespace() {
        let html = "<pre>\n  a\n    b\n</pre>\n<div class=\"a\n  b\" title='x > y'>\n  c\n</div>\n<script>\n  let a = 1\n</script>";
        assert_eq!(
            collapse_whitespace(html),
            "<pre>\n  a\n    b\n</pre><div class=\"a\n  b\" title='x > y'>c</div><script>\n  let a = 1\n</script>"
        );
    }

    #[test]
    fn tags_and_elements() {
        let html =
            r#"<div><div class="a > b" id="x">1<div>2</div></div><divider/></div><link rel="a">"#;
        assert_eq!(
            tags(html, "div"),
            ["<div>", r#"<div class="a > b" id="x">"#, "<div>"]
        );
        assert_eq!(tags(html, "link"), [r#"<link rel="a">"#]);
        assert_eq!(
            element(html, "x"),
            Some(r#"<div class="a > b" id="x">1<div>2</div></div>"#)
        );
        assert_eq!(element(html, "y"), None);
    }

    #[test]
    fn comments_stay() {
        assert_eq!(
            collapse_whitespace("<!-- a\n b -->\n<p>x</p>"),
            "<!-- a\n b --><p>x</p>"
        );
    }

    #[test]
    fn escaping() {
        assert_eq!(
            escaped(r#"a & "b" <c> it's"#),
            "a &amp; &quot;b&quot; &lt;c&gt; it's"
        );
        assert_eq!(unescape(&escaped(r#"a & "b" <c>"#)), r#"a & "b" <c>"#);
    }
}
