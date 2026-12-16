pub use itocore::{DisplayPath, Key, KeyBuf, KeyKind, Seg, SegBuf, describe, segs, to_bufs};

use itocore::{InvalidInput, UnsupportedKey};

pub(crate) enum BadSeg {
    Unsupported(UnsupportedKey),
    Invalid(InvalidInput),
}

pub(crate) type Step<'a> = itocore::path::StrStep<'a>;

pub(crate) fn step<'a>(seg: Seg<'a>) -> Result<Step<'a>, BadSeg> {
    match seg.str_step("HCL") {
        Ok(Some(step)) => Ok(step),
        Ok(None) => Err(BadSeg::Invalid(InvalidInput::path(
            "HCL has no streams of documents, so a path has no document step",
        ))),
        Err(e) => Err(BadSeg::Unsupported(e)),
    }
}
