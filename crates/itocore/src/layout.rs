#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Newline {
    Lf,

    CrLf,
}

impl Newline {
    pub fn as_str(self) -> &'static str {
        match self {
            Newline::Lf => "\n",
            Newline::CrLf => "\r\n",
        }
    }

    pub fn detect(src: &str) -> Option<Newline> {
        let i = src.find(['\n', '\r'])?;
        if src[i..].starts_with("\r\n") {
            Some(Newline::CrLf)
        } else if src.as_bytes()[i] == b'\n' {
            Some(Newline::Lf)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{option} {width} is too wide: the limit is {max}")]
#[non_exhaustive]
pub struct TooWide {
    pub option: &'static str,

    pub width: usize,

    pub max: usize,
}

impl TooWide {
    pub fn check(option: &'static str, width: usize, max: usize) -> Result<(), TooWide> {
        if width > max {
            Err(TooWide { option, width, max })
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newline_detect_finds_the_first_line_break() {
        assert_eq!(Newline::detect("a\nb"), Some(Newline::Lf));
        assert_eq!(Newline::detect("a\r\nb"), Some(Newline::CrLf));
        assert_eq!(Newline::detect("a\rb"), None);
        assert_eq!(Newline::detect("abc"), None);
        assert_eq!(Newline::detect(""), None);
        assert_eq!(Newline::detect("a\r\nb\nc"), Some(Newline::CrLf));
        assert_eq!(Newline::detect("a\nb\r\nc"), Some(Newline::Lf));
        assert_eq!(Newline::detect("é\n"), Some(Newline::Lf));
    }

    #[test]
    fn too_wide_checks_the_limit_exactly() {
        assert_eq!(TooWide::check("indent", 1, 1), Ok(()));
        assert_eq!(TooWide::check("indent", 0, 1), Ok(()));
        let e = TooWide::check("indent", 2, 1).unwrap_err();
        assert_eq!(e.option, "indent");
        assert_eq!((e.width, e.max), (2, 1));
        assert_eq!(e.to_string(), "indent 2 is too wide: the limit is 1");
    }
}
