//! A one-line query over known values that also accepts what was typed, for fields such as a
//! ticket's assignee or milestone. `overlay` routes its keys; the feature named by the purpose
//! supplies the candidates and uses the pick.
use crate::app::{text::TextInput, tickets::TicketPick};

pub(in crate::app) struct Picker {
    pub(in crate::app) purpose: TicketPick,
    pub(in crate::app) query: TextInput,
    candidates: Vec<Candidate>,
    rows: Vec<Row>,
    selected: usize,
}

/// A known value to offer.
pub(in crate::app) struct Candidate {
    /// What choosing it sets; `None` clears the field.
    pub(in crate::app) value: Option<String>,
    pub(in crate::app) label: String,
    /// Shown muted after the label, such as the email behind a name.
    pub(in crate::app) detail: String,
}

/// A row of the filtered list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Row {
    Candidate(usize),
    /// The typed query, offered when no candidate equals it.
    Typed,
}

/// What submitting the picker chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Pick<'a> {
    /// A candidate's value; `None` clears the field.
    Value(Option<&'a str>),
    /// The trimmed query.
    Typed(&'a str),
}

impl Picker {
    pub(in crate::app) fn new(purpose: TicketPick, candidates: Vec<Candidate>) -> Self {
        let mut picker = Self {
            purpose,
            query: TextInput::default(),
            candidates,
            rows: Vec::new(),
            selected: 0,
        };
        picker.refilter();
        picker
    }

    /// Lists the candidates whose label or detail contains the query, then the query itself
    /// unless a candidate equals it. Selects that candidate, or else the first row.
    pub(in crate::app) fn refilter(&mut self) {
        let query = self.query.text().trim();
        let lower = query.to_lowercase();
        let equals = |candidate: &Candidate| {
            !query.is_empty()
                && (candidate.label.eq_ignore_ascii_case(query)
                    || candidate
                        .value
                        .as_deref()
                        .is_some_and(|value| value.eq_ignore_ascii_case(query)))
        };
        self.rows = self
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                candidate.label.to_lowercase().contains(&lower)
                    || candidate.detail.to_lowercase().contains(&lower)
            })
            .map(|(index, _)| Row::Candidate(index))
            .collect();
        let exact = self.rows.iter().position(|row| match row {
            Row::Candidate(index) => self.candidates.get(*index).is_some_and(equals),
            Row::Typed => false,
        });
        if !query.is_empty() && exact.is_none() {
            self.rows.push(Row::Typed);
        }
        self.selected = exact.unwrap_or(0);
    }

    pub(in crate::app) fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub(in crate::app) fn candidate(&self, index: usize) -> Option<&Candidate> {
        self.candidates.get(index)
    }

    pub(in crate::app) const fn selected(&self) -> usize {
        self.selected
    }

    pub(in crate::app) const fn select_previous(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub(in crate::app) fn select_next(&mut self) {
        self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1));
    }

    /// The selected row's value, or `None` when nothing matches.
    pub(in crate::app) fn pick(&self) -> Option<Pick<'_>> {
        match *self.rows.get(self.selected)? {
            Row::Candidate(index) => {
                Some(Pick::Value(self.candidates.get(index)?.value.as_deref()))
            }
            Row::Typed => Some(Pick::Typed(self.query.text().trim())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Candidate, Pick, Picker, Row};
    use crate::app::tickets::TicketPick;

    fn picker() -> Picker {
        let candidate = |value: Option<&str>, label: &str| Candidate {
            value: value.map(str::to_owned),
            label: label.to_owned(),
            detail: value.unwrap_or_default().to_owned(),
        };
        Picker::new(
            TicketPick::Milestone {
                id: String::new(),
                title: String::new(),
                current: None,
            },
            vec![
                candidate(None, "No milestone"),
                candidate(Some("v1.1"), "v1.1"),
                candidate(Some("v2"), "v2"),
            ],
        )
    }

    fn typed(picker: &mut Picker, text: &str) {
        picker.query.paste(text);
        picker.refilter();
    }

    #[test]
    fn lists_everything_until_a_query_then_offers_the_typed_text_last() {
        let mut picker = picker();
        assert_eq!(picker.rows().len(), 3);
        assert_eq!(picker.pick(), Some(Pick::Value(None)));

        typed(&mut picker, "v1");
        assert_eq!(picker.rows(), [Row::Candidate(1), Row::Typed]);
        assert_eq!(picker.pick(), Some(Pick::Value(Some("v1.1"))));
        picker.select_next();
        assert_eq!(picker.pick(), Some(Pick::Typed("v1")));
        picker.select_next();
        assert_eq!(
            picker.pick(),
            Some(Pick::Typed("v1")),
            "stops at the last row"
        );
    }

    #[test]
    fn an_exact_match_is_selected_and_hides_the_typed_row() {
        let mut picker = picker();
        typed(&mut picker, " V2 ");
        assert_eq!(picker.rows(), [Row::Candidate(2)]);
        assert_eq!(picker.pick(), Some(Pick::Value(Some("v2"))));

        let mut picker = picker_with_query("zzz");
        assert_eq!(picker.rows(), [Row::Typed]);
        assert_eq!(picker.pick(), Some(Pick::Typed("zzz")));
        picker.select_previous();
        assert_eq!(picker.pick(), Some(Pick::Typed("zzz")));
    }

    fn picker_with_query(text: &str) -> Picker {
        let mut picker = picker();
        typed(&mut picker, text);
        picker
    }
}
