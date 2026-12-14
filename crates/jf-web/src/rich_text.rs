//! `RichText`: a translated string with the little markup jellyfin-web's
//! translations carry (`<b>Finish</b>`, `<code>…</code>`, `&lt;`), which
//! jellyfin-web puts in as HTML. Only bold, italic, code and line breaks
//! become markup; any other tag stays text, so a translation never adds
//! elements, attributes or scripts to a page.

use leptos::prelude::*;

/// How a run of text looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Look {
    bold: u8,
    italic: u8,
    code: u8,
}

/// A piece of the string.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text { text: String, look: Look },
    LineBreak,
}

/// `text` with its markup shown.
#[component]
pub fn RichText(#[prop(into)] text: String) -> impl IntoView {
    pieces(&text)
        .into_iter()
        .map(|piece| match piece {
            Piece::LineBreak => view! { <br/> }.into_any(),
            Piece::Text { text, look } => {
                let mut view = text.into_any();
                if look.code > 0 {
                    view = view! { <code>{view}</code> }.into_any();
                }
                if look.italic > 0 {
                    view = view! { <em>{view}</em> }.into_any();
                }
                if look.bold > 0 {
                    view = view! { <strong>{view}</strong> }.into_any();
                }
                view
            }
        })
        .collect_view()
}

/// Splits `text` at the tags it knows.
fn pieces(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut look = Look::default();
    let mut run = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        run.push_str(&rest[..start]);
        let after = &rest[start..];
        let tag = after
            .find('>')
            .map(|end| &after[1..end])
            .and_then(|tag| known_tag(tag).map(|known| (known, tag.len() + 2)));
        let Some((known, length)) = tag else {
            run.push('<');
            rest = &after[1..];
            continue;
        };
        if !run.is_empty() {
            pieces.push(Piece::Text {
                text: decode(&std::mem::take(&mut run)),
                look,
            });
        }
        match known {
            Tag::LineBreak => pieces.push(Piece::LineBreak),
            Tag::Open(counter) => *counter.of(&mut look) += 1,
            Tag::Close(counter) => {
                let count = counter.of(&mut look);
                *count = count.saturating_sub(1);
            }
        }
        rest = &after[length..];
    }
    run.push_str(rest);
    if !run.is_empty() {
        pieces.push(Piece::Text {
            text: decode(&run),
            look,
        });
    }
    pieces
}

/// A style a tag switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counter {
    Bold,
    Italic,
    Code,
}

impl Counter {
    fn of(self, look: &mut Look) -> &mut u8 {
        match self {
            Self::Bold => &mut look.bold,
            Self::Italic => &mut look.italic,
            Self::Code => &mut look.code,
        }
    }
}

/// A tag we show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Open(Counter),
    Close(Counter),
    LineBreak,
}

/// The tag between `<` and `>`, if it is one we show (no attributes).
fn known_tag(tag: &str) -> Option<Tag> {
    let tag = tag.trim().trim_end_matches('/').trim().to_ascii_lowercase();
    let (closing, name) = match tag.strip_prefix('/') {
        Some(name) => (true, name),
        None => (false, tag.as_str()),
    };
    let counter = match name {
        "br" if !closing => return Some(Tag::LineBreak),
        "b" | "strong" => Counter::Bold,
        "i" | "em" => Counter::Italic,
        "code" => Counter::Code,
        _ => return None,
    };
    Some(if closing {
        Tag::Close(counter)
    } else {
        Tag::Open(counter)
    })
}

/// `text` with the entities translations use decoded.
fn decode(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str, bold: u8, code: u8) -> Piece {
        Piece::Text {
            text: text.to_owned(),
            look: Look {
                bold,
                italic: 0,
                code,
            },
        }
    }

    #[test]
    fn known_tags_become_looks() {
        assert_eq!(
            pieces("click <b>Finish</b> now"),
            [
                text("click ", 0, 0),
                text("Finish", 1, 0),
                text(" now", 0, 0)
            ]
        );
        assert_eq!(
            pieces("e.g. <code>http://x/<b>&lt;baseurl&gt;</b></code>"),
            [
                text("e.g. ", 0, 0),
                text("http://x/", 0, 1),
                text("<baseurl>", 1, 1)
            ]
        );
        assert_eq!(
            pieces("a<br/>b"),
            [text("a", 0, 0), Piece::LineBreak, text("b", 0, 0)]
        );
    }

    #[test]
    fn other_tags_stay_text() {
        assert_eq!(
            pieces("<a href=x>y</a> <b onclick=z>w</b> 1 < 2 &amp;"),
            [
                text("<a href=x>y</a> <b onclick=z>w", 0, 0),
                text(" 1 < 2 &", 0, 0)
            ],
            "a close without its open is dropped"
        );
        assert_eq!(pieces("</b>x"), [text("x", 0, 0)], "an extra close");
    }
}
