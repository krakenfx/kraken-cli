//! Read the published announcement; only explicitly labeled sections supply
//! structured details.

use crate::FeePromotion;
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use url::Url;

#[derive(Default)]
pub(super) struct Announcement {
    pub text: Option<String>,
    pub commands: Vec<String>,
    pub order_types: Vec<String>,
    pub markets: Vec<String>,
    pub promotions: Vec<FeePromotion>,
}

impl Announcement {
    pub(super) fn read(body: String) -> Self {
        let mut body = body.replace("\r\n", "\n");
        // Notes are printed in a terminal. Preserve paragraphs and tabular
        // text while removing escape characters and other terminal controls.
        body.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
        let body = release_notes(&body).trim();
        let mut announcement = Self::default();
        if body.is_empty() {
            return announcement;
        }
        let mut headings = headings(body).peekable();
        while let Some((name, _, range)) = headings.next() {
            let end = headings
                .peek()
                .map_or(body.len(), |(_, _, next)| next.start);
            let section = &body[range.end..end];
            match name.to_ascii_lowercase().as_str() {
                "new commands" => announcement
                    .commands
                    .extend(labels(section, Feature::Command)),
                "new order types" => announcement
                    .order_types
                    .extend(labels(section, Feature::OrderType)),
                "new markets" => announcement
                    .markets
                    .extend(labels(section, Feature::Market)),
                "fee promotions" | "active fee promotions" => {
                    announcement
                        .promotions
                        .extend(items(section).filter_map(promotion));
                }
                _ => {}
            }
        }
        announcement.text = Some(body.to_owned());
        announcement
    }
}

fn release_notes(body: &str) -> &str {
    let mut start = 0;
    for (name, level, range) in headings(body) {
        if level == HeadingLevel::H2 {
            if name.starts_with("Install kraken-cli ")
                || name.starts_with("Download kraken-cli ")
                || name == "Verifying GitHub Artifact Attestations"
            {
                return &body[start..range.start];
            }
            if name.eq_ignore_ascii_case("Release Notes") && start == 0 {
                start = range.end;
            }
        }
    }
    &body[start..]
}

fn headings(markdown: &str) -> impl Iterator<Item = (&str, HeadingLevel, Range<usize>)> {
    blocks(markdown, 0).filter_map(|(tag, range)| match tag {
        Tag::Heading { level, .. } => {
            let name = markdown[range.clone()].trim().trim_matches('#').trim();
            Some((name, level, range))
        }
        _ => None,
    })
}

// The parser supplies source ranges, so notes keep their original Markdown
// and headings in quotes, examples or fenced code never start a section.
fn blocks(markdown: &str, level: usize) -> impl Iterator<Item = (Tag<'_>, Range<usize>)> {
    let mut depth = 0;
    Parser::new_ext(markdown, Options::ENABLE_TABLES)
        .into_offset_iter()
        .filter_map(move |(event, range)| match event {
            Event::Start(tag) => {
                depth += 1;
                (depth == level + 1).then_some((tag, range))
            }
            Event::End(_) => {
                depth -= 1;
                None
            }
            _ => None,
        })
}

fn items(markdown: &str) -> impl Iterator<Item = String> {
    blocks(markdown, 0)
        .filter_map(|(tag, range)| matches!(tag, Tag::List(_)).then_some(&markdown[range]))
        .flat_map(|list| {
            blocks(list, 1).filter_map(|(tag, range)| {
                if !matches!(tag, Tag::Item) {
                    return None;
                }
                let (_, content) = list[range].trim_start().split_once(char::is_whitespace)?;
                // A tight list omits paragraph tags. Parse its content without the
                // marker to distinguish a wrapped label from nested examples.
                let (Tag::Paragraph, paragraph) = blocks(content, 0).next()? else {
                    return None;
                };
                Some(
                    content[paragraph]
                        .lines()
                        .map(str::trim)
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            })
        })
}

#[derive(Clone, Copy)]
enum Feature {
    Command,
    OrderType,
    Market,
}

impl Feature {
    fn column(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::OrderType => "order type",
            Self::Market => "market",
        }
    }

    fn bare_label(self, label: &str) -> bool {
        let identifier = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        match self {
            // Without Markdown code markup, full sentences can look like a
            // sequence of command arguments. Only a simple invocation is clear.
            Self::Command => {
                matches!(label, "kraken-mcp" | "kraken-shell")
                    || label.strip_prefix("kraken ").is_some_and(identifier)
            }
            Self::OrderType => identifier(label),
            Self::Market => {
                label.bytes().any(|b| b.is_ascii_uppercase())
                    && label.bytes().all(|b| {
                        b.is_ascii_uppercase()
                            || b.is_ascii_digit()
                            || matches!(b, b'/' | b'-' | b'_' | b':')
                    })
            }
        }
    }
}

fn labels(markdown: &str, feature: Feature) -> Vec<String> {
    let mut labels = Vec::new();
    for item in items(markdown) {
        let label = item
            .split_once(" — ")
            .map_or(item.as_str(), |(label, _)| label);
        labels.extend(cell_labels(Parser::new(label), feature));
    }
    for (tag, range) in blocks(markdown, 0) {
        if matches!(tag, Tag::Table(_)) {
            append_table(&markdown[range], feature, &mut labels);
        }
    }
    labels
}

fn append_table(table: &str, feature: Feature, labels: &mut Vec<String>) {
    let mut parser = Parser::new_ext(table, Options::ENABLE_TABLES);
    while let Some(event) = parser.next() {
        let header = matches!(event, Event::Start(Tag::TableHead));
        if !(header || matches!(event, Event::Start(Tag::TableRow))) {
            continue;
        }
        if !matches!(parser.next(), Some(Event::Start(Tag::TableCell))) {
            return;
        }
        let cell = parser
            .by_ref()
            .take_while(|e| !matches!(e, Event::End(TagEnd::TableCell)));
        if header {
            let name: String = cell
                .filter_map(|e| match e {
                    Event::Text(text) => Some(text.into_string()),
                    _ => None,
                })
                .collect();
            if !name
                .trim()
                .trim_end_matches('s')
                .eq_ignore_ascii_case(feature.column())
            {
                return;
            }
        } else {
            labels.extend(cell_labels(cell, feature));
        }
    }
}

fn cell_labels<'a>(events: impl Iterator<Item = Event<'a>>, feature: Feature) -> Vec<String> {
    let mut codes = Vec::new();
    let mut text = String::new();
    for event in events {
        match event {
            Event::Code(code) => codes.push(code.into_string()),
            Event::Text(part) => text.push_str(&part),
            Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) => {}
            _ => return Vec::new(),
        }
    }
    if codes.is_empty() {
        let label = text.trim();
        if !feature.bare_label(label) {
            return Vec::new();
        }
        return vec![label.to_owned()];
    }
    if text.chars().all(|c| c == ',' || c.is_whitespace()) {
        codes
    } else {
        Vec::new()
    }
}

fn promotion(item: String) -> Option<FeePromotion> {
    let mut events = Parser::new(&item);
    let Event::Start(Tag::Paragraph) = events.next()? else {
        return None;
    };
    let Event::Start(Tag::Link { dest_url, .. }) = events.next()? else {
        return None;
    };
    let Event::Text(name) = events.next()? else {
        return None;
    };
    if !matches!(events.next(), Some(Event::End(TagEnd::Link))) {
        return None;
    }
    let dates: String = events
        .take_while(|e| !matches!(e, Event::End(TagEnd::Paragraph)))
        .map(|e| match e {
            Event::Text(text) => Some(text.into_string()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let (start, end) = dates
        .trim()
        .strip_prefix('(')?
        .strip_suffix(')')?
        .split_once(" to ")?;
    let starts_on = start.parse().ok()?;
    let ends_on = end.parse().ok()?;
    let source_url = Url::parse(&dest_url).ok()?;
    if name.trim().is_empty()
        || starts_on > ends_on
        || source_url.scheme() != "https"
        || source_url.host_str().is_none()
        || !source_url.username().is_empty()
        || source_url.password().is_some()
    {
        return None;
    }
    Some(FeePromotion {
        name: name.into_string(),
        starts_on,
        ends_on,
        source_url,
    })
}
