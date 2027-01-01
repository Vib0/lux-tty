//! Reading `hosts.toml`, which people and scripts write too. One wrong value leaves out only the
//! host it is in, and that one stays in the file as it is.

use std::collections::BTreeSet;
use tty_lang::{t, tf};

use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use toml::Value;

use crate::tags::most_careful;
use crate::{Host, Library, Tag, TagColor, clean_tag, hides};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Written {
    folders: BTreeSet<String>,
    closed: BTreeSet<String>,
    order: Option<Value>,
    tag: Option<Value>,
    host: Vec<Value>,
}

impl From<Written> for Library {
    fn from(written: Written) -> Library {
        let mut out = Library {
            folders: written.folders,
            closed: written.closed,
            ..Library::default()
        };
        if let Some(order) = &written.order {
            out.read_order(order);
        }
        // Without any mention of them, there are the first ones.
        if let Some(Value::Array(tags)) = written.tag {
            out.tags = tags.iter().filter_map(described).collect();
        }
        for host in written.host {
            let mut one_tag = host.clone();
            if let Some(tag) = one_tag.get_mut("tag")
                && let Value::Array(several) = tag
            {
                let several = several.iter().filter_map(words);
                *tag = Value::String(most_careful(several, &out.tags));
            }
            match one_tag.try_into() {
                Ok(host) => out.hosts.push(host),
                Err(_) => out.broken.push(host),
            }
        }
        out
    }
}

impl Serialize for Library {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Entry<'a> {
            Host(&'a Host),
            Broken(&'a Value),
        }
        let hosts = self.hosts.iter().map(Entry::Host);
        let hosts: Vec<Entry> = hosts.chain(self.broken.iter().map(Entry::Broken)).collect();
        let mut out = to.serialize_struct("Library", 5)?;
        out.serialize_field("folders", &self.folders)?;
        out.serialize_field("closed", &self.closed)?;
        let order = self.written_order();
        if !order.is_empty() {
            out.serialize_field("order", &order)?;
        }
        out.serialize_field("tag", &self.tags)?;
        out.serialize_field("host", &hosts)?;
        out.end()
    }
}

/// A tag, where only the name is needed. What is left out or makes no sense is as usual.
fn described(tag: &Value) -> Option<Tag> {
    let name = clean_tag(&words(tag.get("name")?)?);
    let usual = Tag::usual(&name);
    let color = tag.get("color").and_then(Value::as_str);
    let production = match tag.get("production") {
        Some(Value::Boolean(on)) => Some(*on),
        Some(Value::String(word)) => match word.to_lowercase().as_str() {
            "true" | "yes" => Some(true),
            "false" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    };
    Some(Tag {
        color: color.map_or(usual.color, TagColor::from),
        production: production.unwrap_or(usual.production),
        name,
    })
}

fn words(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Integer(_) | Value::Float(_) => Some(value.to_string()),
        _ => None,
    }
}

/// A word, which a script may have written as a number. For a tag, the list has already chosen one,
/// if a script wrote several.
pub(crate) fn word<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    let value = Value::deserialize(from)?;
    Ok(words(&value).unwrap_or_default())
}

/// What a broken host is called.
pub(crate) fn title(host: &Value) -> String {
    let word = |key| host.get(key).and_then(words).filter(|w| !w.is_empty());
    word("name")
        .or_else(|| word("address"))
        .or_else(|| {
            host.get("serial")
                .and_then(|s| s.get("port"))
                .and_then(words)
                .filter(|w| !w.is_empty())
        })
        .unwrap_or_else(|| t("A host").into())
}

/// Which value of a broken host makes no sense.
fn reason(host: &Value) -> String {
    let short = |text: String| -> String {
        let seen = text.chars().filter(|c| !hides(*c));
        seen.take(40).collect()
    };
    let wrong = |(key, value): (&String, &Value)| {
        let alone = toml::Table::from_iter([(key.clone(), value.clone())]);
        let bad = Value::Table(alone).try_into::<Host>().is_err();
        bad.then(|| {
            tf!(
                "{key} can't be {value}",
                key = short(key.clone()),
                value = short(value.to_string())
            )
        })
    };
    let mut wrong = host.as_table().into_iter().flatten().filter_map(wrong);
    wrong.next().unwrap_or_else(|| t("it can't be read").into())
}

impl Library {
    pub(crate) fn is_left_out(&self, name: &str) -> bool {
        self.broken.iter().any(|host| title(host) == name)
    }

    /// The hosts that were left out, each with what is wrong in the file.
    pub fn problems(&self) -> Vec<String> {
        let about = |host: &Value| {
            let name: String = title(host)
                .chars()
                .filter(|c| !hides(*c))
                .take(60)
                .collect();
            format!("{name}: {}", reason(host))
        };
        self.broken.iter().map(about).collect()
    }
}
