//! Tags of hosts, as the list of hosts describes them: a name, a colour, and how careful to be.

use serde::Serialize;
use tty_lang::{t, tf};

use crate::hides;
use crate::hosts::{Host, HostId, Library};

/// Each theme has its own shade of these, so that they can be read on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TagColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    /// Also any other word.
    #[default]
    Gray,
}

impl TagColor {
    pub const ALL: [TagColor; 8] = [
        TagColor::Red,
        TagColor::Orange,
        TagColor::Yellow,
        TagColor::Green,
        TagColor::Teal,
        TagColor::Blue,
        TagColor::Purple,
        TagColor::Gray,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TagColor::Red => t("Red"),
            TagColor::Orange => t("Orange"),
            TagColor::Yellow => t("Yellow"),
            TagColor::Green => t("Green"),
            TagColor::Teal => t("Teal"),
            TagColor::Blue => t("Blue"),
            TagColor::Purple => t("Purple"),
            TagColor::Gray => t("Gray"),
        }
    }
}

impl From<&str> for TagColor {
    fn from(word: &str) -> TagColor {
        let is = |c: &TagColor| c.name().eq_ignore_ascii_case(word.trim());
        TagColor::ALL.into_iter().find(is).unwrap_or_default()
    }
}

/// `[[tag]]` in `hosts.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub name: String,
    pub color: TagColor,
    /// Hosts with it get the red frame and the questions before something risky.
    pub production: bool,
}

/// The tags there were before one could make their own.
const PROD: &str = "prod";
const TEST: &str = "test";
const HOME: &str = "home";

fn word_means(word: &str) -> Option<&'static str> {
    Some(match word {
        "prod" | "production" | "produktion" | "prd" | "live" => PROD,
        "test" | "testing" | "tst" | "staging" | "stage" | "stag" | "stg" | "dev"
        | "development" | "qa" | "uat" | "int" | "integration" | "pre" | "preprod"
        | "preproduction" | "abn" | "abnahme" => TEST,
        "home" | "homelab" | "lab" => HOME,
        _ => return None,
    })
}

fn split_words(name: &str) -> Vec<String> {
    let name = name.to_lowercase();
    let words = name.split(|c: char| !c.is_alphabetic());
    words.filter(|w| !w.is_empty()).map(Into::into).collect()
}

/// Which of these a name means: `eu-prod` is production, `pre-prod` and `non-prod` are not.
fn meaning(name: &str) -> Option<&'static str> {
    let mut home = None;
    for word in split_words(name) {
        match word_means(&word) {
            Some(HOME) => home = Some(HOME),
            None if matches!(word.as_str(), "non" | "not" | "no") => return None,
            None => {}
            found => return found,
        }
    }
    home
}

impl Tag {
    /// The longest name, in characters.
    pub const LONGEST: usize = 32;
    /// More than fit in a menu. Hosts can have others, which are then like [`Tag::usual`], so any
    /// described as production are kept beyond that.
    const MOST: usize = 100;

    /// How a tag is that nobody described. What sounds like production counts as that.
    pub fn usual(name: &str) -> Tag {
        const OTHERS: [TagColor; 4] = [
            TagColor::Purple,
            TagColor::Teal,
            TagColor::Orange,
            TagColor::Green,
        ];
        let meaning = meaning(name);
        let sum: usize = name.to_lowercase().bytes().map(usize::from).sum();
        Tag {
            name: name.into(),
            color: match meaning {
                Some(PROD) => TagColor::Red,
                Some(TEST) => TagColor::Yellow,
                Some(_) => TagColor::Blue,
                None => OTHERS[sum % OTHERS.len()],
            },
            production: meaning == Some(PROD),
        }
    }

    pub(crate) fn first_ones() -> Vec<Tag> {
        [PROD, TEST, HOME].map(Tag::usual).into()
    }

    pub fn is_called(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.to_lowercase()
    }

    /// For the few places where it stands beside a name.
    pub fn label(&self) -> String {
        self.name.to_uppercase()
    }
}

/// A tag's name on one line, without what can't be seen. Empty for no tag.
pub fn clean_tag(name: &str) -> String {
    let seen: String = name.chars().filter(|c| !hides(*c)).collect();
    let short: String = seen.trim().chars().take(Tag::LONGEST).collect();
    match short.trim() {
        none if none.eq_ignore_ascii_case("none") => String::new(),
        name => name.into(),
    }
}

/// The one tag to keep of several: one that counts as production, or else one that is described, or
/// has a usual meaning, or the first.
pub(crate) fn most_careful(names: impl Iterator<Item = String>, tags: &[Tag]) -> String {
    let names = names.map(|n| clean_tag(&n));
    let names: Vec<String> = names
        .filter(|n| n.chars().any(char::is_alphanumeric) && !n.eq_ignore_ascii_case("n/a"))
        .collect();
    let is_described = |n: &str| tags.iter().any(|t| t.is_called(n));
    let is_prod = |n: &str| match is_described(n) {
        // There may be two of that name.
        true => tags.iter().any(|t| t.is_called(n) && t.production),
        false => Tag::usual(n).production,
    };
    let find = |fits: &dyn Fn(&str) -> bool| names.iter().find(|n| fits(n));
    let one = find(&is_prod)
        .or_else(|| find(&is_described))
        .or_else(|| find(&|n| meaning(n).is_some()))
        .or(names.first());
    one.cloned().unwrap_or_default()
}

impl Library {
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }

    pub fn tag(&self, name: &str) -> Option<&Tag> {
        self.tags.iter().find(|t| t.is_called(name))
    }

    /// The tag of a host, which need not be in the list.
    pub fn tag_of(&self, host: &Host) -> Option<Tag> {
        let name = host.tag.as_str();
        let tag = || self.tag(name).cloned().unwrap_or_else(|| Tag::usual(name));
        (!name.is_empty()).then(tag)
    }

    pub fn is_prod(&self, host: &Host) -> bool {
        self.tag_of(host).is_some_and(|t| t.production)
    }

    /// The name as the list writes it. A tag that is new to it gets described.
    pub(crate) fn settle_tag(&mut self, name: &str) -> String {
        let name = clean_tag(name);
        if let Some(tag) = self.tag(&name) {
            return tag.name.clone();
        }
        if !name.is_empty() && self.tags.len() < Tag::MOST {
            self.tags.push(Tag::usual(&name));
        }
        name
    }

    /// Makes sense of tags written by hand or by another program.
    pub(crate) fn repair_tags(&mut self) {
        for mut tag in std::mem::take(&mut self.tags) {
            tag.name = clean_tag(&tag.name);
            let room = self.tags.len() < Tag::MOST;
            match self.tags.iter_mut().find(|t| t.is_called(&tag.name)) {
                Some(first) => first.production |= tag.production,
                None if (room || tag.production) && !tag.name.is_empty() => self.tags.push(tag),
                None => {}
            }
        }
        for at in 0..self.hosts.len() {
            if !self.hosts[at].tag.is_empty() {
                let name = std::mem::take(&mut self.hosts[at].tag);
                self.hosts[at].tag = self.settle_tag(&name);
            }
        }
    }

    /// Adds a host that comes from another program, which has its own words for tags. Those that
    /// mean the same as one of the first tags become that one, if it is still there.
    pub fn bring(&mut self, mut host: Host) -> HostId {
        let name = match self.tag(&clean_tag(&host.tag)) {
            Some(tag) => tag.name.clone(),
            None => {
                let several = host.tag.split([',', ';', '|']).map(Into::into);
                most_careful(several, &self.tags)
            }
        };
        // `prod-eu` says more than `prod`, so it stays.
        let one_word = split_words(&name).len() == 1;
        let same = meaning(&name).filter(|_| one_word && self.tag(&name).is_none());
        host.tag = match same.and_then(|same| self.tag(same)) {
            // Someone may have made another thing of it.
            Some(tag) if tag.production == Tag::usual(&name).production => tag.name.clone(),
            _ => name,
        };
        self.put(host)
    }

    /// Gives the hosts a tag, or none if it has no name.
    pub fn mark(&mut self, hosts: &[HostId], tag: &str) {
        let tag = self.settle_tag(tag);
        for host in self.hosts.iter_mut().filter(|h| hosts.contains(&h.id)) {
            host.tag.clone_from(&tag);
        }
    }

    /// Changes tags all at once, each given with the name it had, or none if it is new. The hosts go
    /// along with a new name, and those of a removed one have none. Other tags stay.
    pub fn change_tags(
        &mut self,
        edits: &[(String, Tag)],
        removed: &[String],
    ) -> Result<(), String> {
        let mut tags: Vec<Tag> = Vec::new();
        for (_, tag) in edits {
            let name = clean_tag(&tag.name);
            if name.is_empty() {
                return Err(t("Tag name required").into());
            }
            if tags.iter().any(|t| t.is_called(&name)) {
                return Err(tf!("Duplicate tag name {name}", name));
            }
            tags.push(Tag {
                name,
                ..tag.clone()
            });
        }
        let is = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        // Such as one that another window made in the meantime.
        for tag in &self.tags {
            let known = edits.iter().map(|(old, _)| old).chain(removed);
            if !known.into_iter().any(|old| tag.is_called(old))
                && !tags.iter().any(|t| t.is_called(&tag.name))
            {
                tags.push(tag.clone());
            }
        }
        for host in self.hosts.iter_mut().filter(|h| !h.tag.is_empty()) {
            let new = edits.iter().position(|(old, _)| is(old, &host.tag));
            match new {
                Some(at) => host.tag.clone_from(&tags[at].name),
                None if removed.iter().any(|old| is(old, &host.tag)) => host.tag.clear(),
                None => {}
            }
        }
        self.tags = tags;
        Ok(())
    }

    /// Takes over the tags of another list. Those that are here but differ stay, unless `replace`
    /// is set.
    pub(crate) fn merge_tags(&mut self, other: &Library, replace: bool) {
        // Nothing was done with the ones here yet.
        if self.hosts.is_empty() && self.tags == Tag::first_ones() {
            self.tags.clone_from(&other.tags);
            return;
        }
        for tag in &other.tags {
            let room = self.tags.len() < Tag::MOST;
            match self.tags.iter_mut().find(|t| t.is_called(&tag.name)) {
                // The name stays as it is, as the hosts here have it.
                Some(mine) if replace => {
                    (mine.color, mine.production) = (tag.color, tag.production);
                }
                Some(_) => {}
                None if room || tag.production => self.tags.push(tag.clone()),
                None => {}
            }
        }
    }
}
