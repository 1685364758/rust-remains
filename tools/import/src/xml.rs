//! Small, owned trees for the game tables. Text fragments keep their XML order.
use anyhow::{Context, Result};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Debug, Default, Clone)]
pub struct Node {
    pub tag: String,
    pub attrs: BTreeMap<String, String>,
    pub text: String,
    pub children: Vec<Node>,
    pub tail: String,
}

impl Node {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    pub fn attr(&self, name: &str) -> &str {
        self.get(name).unwrap_or_default()
    }

    pub fn value<T: std::str::FromStr>(&self, key: &str, default: T) -> Result<T> {
        match self.get(key) {
            Some(raw) => raw
                .parse()
                .map_err(|_| anyhow::anyhow!("{} {} {key}={raw}", self.tag, self.attr("id"))),
            None => Ok(default),
        }
    }

    pub fn named<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |n| n.tag == tag)
    }

    pub fn child(&self, tag: &str) -> Option<&Self> {
        self.children.iter().find(|n| n.tag == tag)
    }

    pub fn itertext(&self) -> String {
        let mut text = self.text.clone();
        for node in &self.children {
            text.push_str(&node.itertext());
            text.push_str(&node.tail);
        }
        text
    }

    fn from_xml(element: roxmltree::Node<'_, '_>) -> Self {
        let mut node = Self {
            tag: element.tag_name().name().into(),
            attrs: element
                .attributes()
                .map(|a| (a.name().into(), a.value().into()))
                .collect(),
            ..Self::default()
        };
        for child in element.children() {
            if child.is_element() {
                node.children.push(Self::from_xml(child));
            } else if child.is_text() {
                let slot = match node.children.last_mut() {
                    Some(last) => &mut last.tail,
                    None => &mut node.text,
                };
                slot.push_str(child.text().unwrap_or_default());
            }
        }
        node
    }
}

pub fn parse(text: &str) -> Result<Node> {
    let doc = roxmltree::Document::parse(text)?;
    Ok(Node::from_xml(doc.root_element()))
}

pub fn read(path: impl AsRef<Path>) -> Result<Node> {
    let path = path.as_ref();
    parse(&fs::read_to_string(path).with_context(|| path.display().to_string())?)
        .with_context(|| path.display().to_string())
}

pub fn tables(raw: &[u8]) -> Result<(Node, Node)> {
    use regex::bytes::Regex;
    let table = |pattern: &str| -> Result<&[u8]> {
        let block = Regex::new(pattern)?
            .find(raw)
            .context("missing embedded game table")?;
        Ok(block.as_bytes())
    };
    // Disabled editor snippets contain invalid XML comments.
    let all = table("(?s-u)<all>\\s*<unit id='training'.*?</all>")?;
    let game = table("(?s-u)<game>.*?</game>")?;
    let data = Regex::new("(?s-u)<!--.*?-->")?.replace_all(all, &b""[..]);
    Ok((
        parse(std::str::from_utf8(&data)?)?,
        parse(&std::str::from_utf8(game)?.replace("<! act=\"control off\"/>", ""))?,
    ))
}
