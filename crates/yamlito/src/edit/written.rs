use crate::SyntaxTree;
use crate::edit::EditError;
use crate::style::Style;
use crate::value::{Value, decode, same_shapes};

pub(crate) struct Written {
    pub(crate) text: String,

    pub(crate) tree: SyntaxTree,
}

impl Written {
    pub(crate) fn new(value: &Value, style: &Style) -> Result<Self, EditError> {
        let unfaithful = || EditError::internal("the value cannot be written faithfully");
        let text = value
            .to_yaml_string_styled(style)
            .map_err(EditError::from)?;
        let tree = crate::parse(&text).map_err(|_| unfaithful())?;
        let read_back = decode::shape_of_stream(&tree).map_err(|_| unfaithful())?;

        if !same_shapes(&read_back, std::slice::from_ref(value)) {
            return Err(unfaithful());
        }
        Ok(Self { text, tree })
    }

    pub(crate) fn lines(&self) -> Vec<&str> {
        lines_of(&self.text)
    }
}

pub(crate) fn lines_of(text: &str) -> Vec<&str> {
    text.strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect()
}

pub(crate) fn indent_rest<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    indent: &str,
    nl: &str,
) -> String {
    let mut lines = lines.into_iter();
    let mut out = lines.next().unwrap_or_default().to_string();
    append_indented(&mut out, lines, indent, nl);
    out
}

pub(crate) fn append_indented<'a>(
    out: &mut String,
    lines: impl IntoIterator<Item = &'a str>,
    indent: &str,
    nl: &str,
) {
    for line in lines {
        out.push_str(nl);
        if !line.is_empty() {
            out.push_str(indent);
        }
        out.push_str(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rest_lines_are_indented_and_joined_with_the_line_break() {
        assert_eq!(
            indent_rest(["a:", "  b", "", "  c"], "    ", "\r\n"),
            "a:\r\n      b\r\n\r\n      c"
        );
        assert_eq!(indent_rest(["only"], "    ", "\n"), "only");

        assert_eq!(indent_rest(["|", "  ", "x"], "  ", "\n"), "|\n    \n  x");
    }

    #[test]
    fn a_written_value_is_read_back() {
        let style = Style::for_build(crate::layout::Widths::SAMPLED);
        let written = Written::new(&Value::Array(vec![Value::Float(f64::NAN)]), &style).unwrap();
        assert_eq!(written.lines(), ["- .nan"]);
        let written = Written::new(&Value::String("a\nb\n".into()), &style).unwrap();
        assert!(written.lines().len() > 1);
    }
}
