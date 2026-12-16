use crate::layout::Widths;
use crate::quoting::{as_double_quoted, as_single_quoted, quote_scalar_block, quote_scalar_flow};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Quote {
    Single,
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Style {
    pub(crate) indent: usize,

    pub(crate) seq_indent: usize,

    pub(crate) flow_comma_space: bool,

    pub(crate) flow_map_padding: bool,

    pub(crate) flow_seq_padding: bool,

    pub(crate) quote: Quote,

    pub(crate) key_quote: Option<Quote>,

    pub(crate) value_quote: Option<Quote>,

    pub(crate) newline: Option<&'static str>,
}

impl Style {
    pub(crate) const DEFAULT: Style = Style {
        indent: 2,
        seq_indent: 2,
        flow_comma_space: true,
        flow_map_padding: false,
        flow_seq_padding: false,
        quote: Quote::Single,
        key_quote: None,
        value_quote: None,
        newline: None,
    };

    pub(crate) fn for_build(layout: Widths) -> Style {
        layout.over(Style::DEFAULT)
    }

    pub(crate) fn inner(self) -> Style {
        Style {
            key_quote: None,
            value_quote: None,
            ..self
        }
    }

    pub(crate) fn for_key(self) -> Style {
        Style {
            value_quote: self.key_quote,
            ..self
        }
    }

    pub(crate) fn string(&self, s: &str, forced: Option<Quote>, flow: bool) -> String {
        match forced {
            Some(Quote::Single) => as_single_quoted(s).unwrap_or_else(|| as_double_quoted(s)),
            Some(Quote::Double) => as_double_quoted(s),
            None => {
                let text = if flow {
                    quote_scalar_flow(s)
                } else {
                    quote_scalar_block(s)
                };

                if self.quote == Quote::Double && text.starts_with('\'') {
                    as_double_quoted(s)
                } else {
                    text
                }
            }
        }
    }

    pub(crate) fn flow_separator(&self) -> &'static str {
        if self.flow_comma_space { ", " } else { "," }
    }

    pub(crate) fn flow_padding(&self, mapping: bool) -> &'static str {
        let padded = if mapping {
            self.flow_map_padding
        } else {
            self.flow_seq_padding
        };
        if padded { " " } else { "" }
    }
}
