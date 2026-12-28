//! Res.txt formatting shared by Pip-Buck fields and first-pickup lessons.
use super::*;

impl Content {
    pub(crate) fn formatted(
        &self,
        lang: &Language,
        key: &str,
        keys: &Bindings,
        palette: (Color, Color),
        top: bool,
    ) -> Spans {
        let Some((text, actions)) = lang.0.get(key) else {
            return Vec::new();
        };
        format_spans(text, palette, top, |index| {
            let action = actions.split(',').nth(index).filter(|s| !s.is_empty())?;
            Some(self.key_name(action, keys))
        })
    }
}

// Parse the translation, never the substituted key name. Rebinding to a
// literal bracket or @ must not change the formatting of the next word.
fn format_spans(
    mut text: &str,
    (normal, highlight): (Color, Color),
    top: bool,
    key: impl Fn(usize) -> Option<String>,
) -> Spans {
    let mut spans = Vec::new();
    let mut color = normal;
    while let Some(i) = text.find(['[', ']', '@']) {
        if i > 0 {
            spans.push((text[..i].to_owned(), color));
        }
        text = &text[i..];
        let marker = text.as_bytes()[0];
        text = &text[1..];
        match marker {
            b'[' if text.starts_with("br]") => {
                spans.push(("\n".into(), color));
                text = &text[3..];
            }
            b'[' if text.contains(']') => color = highlight,
            b']' if color == highlight => color = normal,
            b'@' => {
                if let Some(&digit @ b'1'..=b'9') = text.as_bytes().first()
                    && let Some(name) = key(usize::from(digit - b'1'))
                {
                    spans.push((name, highlight));
                    text = &text[1..];
                } else {
                    // PipPage.setTopText uses a bare @ as a line break.
                    spans.push((if top { "\n" } else { "@" }.into(), color));
                }
            }
            _ => spans.push((char::from(marker).to_string(), color)),
        }
    }
    if !text.is_empty() {
        spans.push((text.to_owned(), color));
    }
    spans
}

#[test]
fn emphasis_and_top_breaks_preserve_remapped_keys() {
    let spans = format_spans("[A]@2[br]@1@B", (MINT, YELLOW), true, |i| {
        Some(["[", "Mouse4"][i].into())
    });
    let text: String = spans.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(text, "AMouse4\n[\nB");
    assert_eq!(spans[0].1, YELLOW);
    assert_eq!(spans[1].1, YELLOW);
    assert_eq!(spans[3].1, YELLOW);
    assert_eq!(spans.last().unwrap().1, MINT);
}
