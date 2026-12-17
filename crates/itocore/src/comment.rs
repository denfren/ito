use std::fmt;

use crate::error::{Classify, ErrorClass};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CommentSlot {
    Leading,

    Key,

    Trailing,
}

impl CommentSlot {
    pub fn name(self) -> &'static str {
        match self {
            CommentSlot::Leading => "leading",
            CommentSlot::Key => "key",
            CommentSlot::Trailing => "trailing",
        }
    }

    pub fn is_single_line(self) -> bool {
        !matches!(self, CommentSlot::Leading)
    }
}

impl fmt::Display for CommentSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{message}")]
#[non_exhaustive]
pub struct CommentError {
    pub slot: CommentSlot,

    pub kind: CommentErrorKind,

    pub message: String,

    pub reason: String,

    pub hint: Option<CommentHint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CommentHint {
    ValueOnNextLine,
}

impl CommentError {
    #[must_use]
    pub fn with_hint(mut self, hint: CommentHint) -> Self {
        self.hint = Some(hint);
        self
    }

    pub fn new(slot: CommentSlot, kind: CommentErrorKind, reason: impl fmt::Display) -> Self {
        Self::of("set", slot, kind, reason)
    }

    pub fn of(
        verb: &str,
        slot: CommentSlot,
        kind: CommentErrorKind,
        reason: impl fmt::Display,
    ) -> Self {
        let reason = reason.to_string();
        Self {
            slot,
            kind,
            message: format!("cannot {verb} a {} comment: {reason}", slot.name()),
            reason,
            hint: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CommentErrorKind {
    NoSlot { instead: Option<CommentSlot> },

    LineBreak,

    InvalidChar { ch: char },

    BlockClose,

    StaleHandle,

    Rejected,
}

impl Classify for CommentError {
    fn class(&self) -> ErrorClass {
        match self.kind {
            CommentErrorKind::NoSlot { .. } => ErrorClass::Unrepresentable,
            CommentErrorKind::Rejected => ErrorClass::Internal,
            _ => ErrorClass::InvalidInput,
        }
    }
}

pub fn check_comment_text(slot: CommentSlot, text: &str) -> Result<(), CommentError> {
    if slot.is_single_line() {
        if text.contains(['\n', '\r']) {
            return Err(CommentError::new(
                slot,
                CommentErrorKind::LineBreak,
                format_args!("a {} comment is one line", slot.name()),
            ));
        }
    } else {
        let bytes = text.as_bytes();
        let lone_cr = bytes
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'\r' && bytes.get(i + 1) != Some(&b'\n'));
        if lone_cr {
            return Err(CommentError::new(
                slot,
                CommentErrorKind::LineBreak,
                "a carriage return is only allowed as part of a \\r\\n line break",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Marker {
    Hash,

    Slashes,

    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentStyle {
    pub marker: Marker,

    pub after: bool,

    pub before_close: bool,

    pub empty: bool,
}

impl CommentStyle {
    pub fn new(marker: Marker) -> Self {
        CommentStyle {
            marker,
            after: true,
            before_close: true,
            empty: true,
        }
    }

    pub fn of(text: &str) -> Self {
        if let Some(body) = text.strip_prefix("/*") {
            let body = body.strip_suffix("*/").unwrap_or(body);
            let after = body.starts_with(' ');
            let empty = body.trim().is_empty();
            let body = body.strip_prefix(' ').unwrap_or(body);
            CommentStyle {
                marker: Marker::Block,
                after,
                before_close: body.ends_with(' '),
                empty,
            }
        } else if let Some(body) = text.strip_prefix("//") {
            CommentStyle {
                marker: Marker::Slashes,
                after: body.starts_with(' '),
                before_close: false,
                empty: body.trim().is_empty(),
            }
        } else {
            let body = text.strip_prefix('#').unwrap_or(text);
            CommentStyle {
                marker: Marker::Hash,
                after: body.starts_with(' '),
                before_close: false,
                empty: body.trim().is_empty(),
            }
        }
    }

    pub fn first<'a>(texts: impl IntoIterator<Item = &'a str>, new: Marker) -> Self {
        let styles: Vec<CommentStyle> = texts.into_iter().map(CommentStyle::of).collect();
        let Some(&first) = styles.first() else {
            return CommentStyle::new(new);
        };
        if !first.empty {
            return first;
        }
        let evidence = styles.iter().find(|s| !s.empty && s.marker == first.marker);

        evidence.map_or(first, |e| CommentStyle {
            after: e.after,
            before_close: e.before_close,
            empty: false,
            ..first
        })
    }

    pub fn line(self, verb: &str, slot: CommentSlot, text: &str) -> Result<String, CommentError> {
        let sp = |on: bool| if on { " " } else { "" };

        let this = if self.empty && !text.is_empty() {
            CommentStyle {
                after: true,
                before_close: true,
                ..self
            }
        } else {
            self
        };
        Ok(match (this.marker, text.is_empty()) {
            (Marker::Hash, true) => "#".to_string(),
            (Marker::Hash, false) => format!("#{}{text}", sp(this.after)),
            (Marker::Slashes, true) => "//".to_string(),
            (Marker::Slashes, false) => format!("//{}{text}", sp(this.after)),
            (Marker::Block, true) => format!("/*{}*/", sp(this.after)),
            (Marker::Block, false) if text.contains("*/") => {
                return Err(CommentError::of(
                    verb,
                    slot,
                    CommentErrorKind::BlockClose,
                    "the text contains `*/` and cannot be written inside the `/* */` comment it replaces",
                ));
            }
            (Marker::Block, false) => {
                format!("/*{}{text}{}*/", sp(this.after), sp(this.before_close))
            }
        })
    }
}

pub fn payload(text: &str) -> &str {
    let body = if let Some(rest) = text.strip_prefix("/*") {
        let rest = rest.strip_suffix("*/").unwrap_or(rest);
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        return rest.strip_suffix(' ').unwrap_or(rest);
    } else if let Some(rest) = text.strip_prefix("//") {
        rest
    } else {
        text.strip_prefix('#').unwrap_or(text)
    };
    body.strip_prefix(' ').unwrap_or(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes() {
        let e = CommentError::new(
            CommentSlot::Key,
            CommentErrorKind::NoSlot {
                instead: Some(CommentSlot::Trailing),
            },
            "the value is on the key's line",
        );
        assert_eq!(e.class(), ErrorClass::Unrepresentable);
        let e = CommentError::of(
            "remove",
            CommentSlot::Leading,
            CommentErrorKind::StaleHandle,
            "stale",
        );
        assert_eq!(e.class(), ErrorClass::InvalidInput);
        assert_eq!(e.message, "cannot remove a leading comment: stale");
        let e = CommentError::new(CommentSlot::Leading, CommentErrorKind::Rejected, "x");
        assert_eq!(e.class(), ErrorClass::Internal);
    }

    #[test]
    fn line_breaks() {
        assert!(check_comment_text(CommentSlot::Key, "a\rb").is_err());
        assert!(check_comment_text(CommentSlot::Leading, "a\r").is_err());
        assert!(check_comment_text(CommentSlot::Leading, "\n\n").is_ok());

        for slot in [CommentSlot::Key, CommentSlot::Trailing] {
            for text in ["a\nb", "a\r\nb", "a\rb", "\n"] {
                let e = check_comment_text(slot, text).unwrap_err();
                assert_eq!(e.slot, slot, "{slot} {text:?}");
                assert_eq!(e.kind, CommentErrorKind::LineBreak, "{slot} {text:?}");
                assert_eq!(
                    e.message,
                    format!(
                        "cannot set a {} comment: a {} comment is one line",
                        slot.name(),
                        slot.name()
                    )
                );
            }
            assert!(check_comment_text(slot, "one line").is_ok());
        }
        for text in ["a\r\nb", "line 1\nline 2"] {
            assert!(
                check_comment_text(CommentSlot::Leading, text).is_ok(),
                "{text:?}"
            );
        }
        let e = check_comment_text(CommentSlot::Leading, "a\r").unwrap_err();
        assert_eq!(e.kind, CommentErrorKind::LineBreak);
        assert!(check_comment_text(CommentSlot::Leading, "a\rb").is_err());
        assert!(check_comment_text(CommentSlot::Leading, "a\r\nb\rc").is_err());
    }

    #[test]
    fn style_round_trips_payload() {
        let set = |t: &str| {
            let style = CommentStyle::first([t], Marker::Slashes);
            style
                .line("set", CommentSlot::Trailing, payload(t))
                .unwrap()
        };
        for t in [
            "# x  ", "//x", "// x ", "/* x  */", "/*x*/", "/* x*/", "/*x */",
        ] {
            assert_eq!(set(t), t, "{t:?}");
        }
    }

    #[test]
    fn empty_is_no_evidence_and_block_refuses_close() {
        let first = CommentStyle::first(["//", "//x", "// y"], Marker::Hash);
        assert_eq!(first.line("set", CommentSlot::Leading, "z").unwrap(), "//z");
        let bare = CommentStyle::first(["//"], Marker::Hash);
        assert_eq!(bare.line("set", CommentSlot::Leading, "z").unwrap(), "// z");
        assert_eq!(
            CommentStyle::first([], Marker::Hash)
                .line("set", CommentSlot::Key, "z")
                .unwrap(),
            "# z"
        );
        let e = CommentStyle::of("/* a */")
            .line("remove", CommentSlot::Key, "a*/b")
            .unwrap_err();
        assert_eq!(e.kind, CommentErrorKind::BlockClose);
        assert!(e.message.starts_with("cannot remove a key comment"));
    }
}
