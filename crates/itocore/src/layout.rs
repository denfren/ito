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
