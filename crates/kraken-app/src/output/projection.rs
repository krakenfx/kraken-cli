use super::cell;
use serde::Serialize;
use serde_json::Value;

/// A reply that renders its own table from its typed fields. Its JSON is its
/// own `Serialize`; a reply without a table of its own goes through
/// [`super::CommandOutput::field_table`].
pub(crate) trait OwnTable: Serialize {
    fn table(&self) -> Table;
}

/// A venue adapter prepares one view that JSON and table output can both
/// borrow.
pub(crate) trait IsoView: Serialize {
    type View<'a>: Serialize
    where
        Self: 'a;

    fn iso_view(&self) -> Self::View<'_>;
}

/// Where facts about the whole output (mode, workspace, session) go, declared
/// by whoever builds the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableKind {
    /// One record per row: a label row would read as a bogus record, so the
    /// facts ride the footer.
    Records,
    /// One `label | value` fact per row: the facts join the rows.
    Fields,
    /// One cell of prose: the facts stay in the JSON.
    Note,
}

pub(crate) struct Table {
    pub(super) kind: TableKind,
    pub(crate) headers: Vec<String>,
    pub(crate) rows: Vec<Vec<String>>,
    /// Table mode only: JSON carries the same facts as fields.
    pub(crate) footer: Vec<String>,
}

impl Table {
    fn new(kind: TableKind, headers: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        Self {
            kind,
            headers,
            rows,
            footer: Vec::new(),
        }
    }

    pub(crate) fn records(
        headers: impl IntoIterator<Item = impl Into<String>>,
        rows: Vec<Vec<String>>,
    ) -> Self {
        Self::new(
            TableKind::Records,
            headers.into_iter().map(Into::into).collect(),
            rows,
        )
    }

    /// One `Field` / `Value` row per pair.
    pub(crate) fn key_value<K: Into<String>>(pairs: impl IntoIterator<Item = (K, String)>) -> Self {
        Self::new(
            TableKind::Fields,
            vec!["Field".into(), "Value".into()],
            pairs
                .into_iter()
                .map(|(field, value)| vec![field.into(), value])
                .collect(),
        )
    }

    /// A JSON object's fields, an array's items by index, or a lone value.
    pub(super) fn json_fields(reply: &Value) -> Self {
        let rows: Vec<(String, String)> = if let Some(object) = reply.as_object() {
            object
                .iter()
                .map(|(field, value)| (field.clone(), cell(value)))
                .collect()
        } else if let Some(items) = reply.as_array() {
            items
                .iter()
                .enumerate()
                .map(|(index, item)| (format!("[{index}]"), item.to_string()))
                .collect()
        } else {
            vec![("Result".into(), reply.to_string())]
        };
        Self::key_value(rows)
    }

    pub(super) fn note(header: &str, text: String) -> Self {
        Self::new(TableKind::Note, vec![header.into()], vec![vec![text]])
    }

    /// One cell sending the reader to the JSON, for a reply too deep to
    /// tabulate.
    pub(crate) fn see_json(what: &str) -> Self {
        Self::note("Data", format!("{what} data returned (see JSON output)"))
    }
}
