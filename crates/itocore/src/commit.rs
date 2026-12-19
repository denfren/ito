use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use crate::pos::{TextRange, TextSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ErrorKey<K> {
    pub kind: K,

    pub offset: TextSize,
}

impl<K> ErrorKey<K> {
    pub fn new(kind: K, offset: TextSize) -> Self {
        Self { kind, offset }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start: usize,

    pub end: usize,

    pub text: String,
}

impl TextEdit {
    pub fn replace(start: usize, end: usize, text: impl Into<String>) -> Self {
        Self {
            start,
            end,
            text: text.into(),
        }
    }

    pub fn replace_range(range: Range<usize>, text: impl Into<String>) -> Self {
        Self::replace(range.start, range.end, text)
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::replace(at, at, text)
    }

    pub fn delete(start: usize, end: usize) -> Self {
        Self::replace(start, end, "")
    }

    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Splice {
    pub range: TextRange,

    pub new_len: TextSize,
}

impl Splice {
    pub fn new(range: TextRange, new_len: TextSize) -> Self {
        Self { range, new_len }
    }

    pub fn replace(range: Range<usize>, text: &str) -> Self {
        Self::new(
            crate::pos::text_range(range),
            crate::pos::text_size(text.len()),
        )
    }

    pub fn insert(at: usize, text: &str) -> Self {
        Self::replace(at..at, text)
    }

    pub fn delete(range: Range<usize>) -> Self {
        Self::replace(range, "")
    }

    pub fn replace_len(range: Range<usize>, new_len: usize) -> Self {
        Self::new(
            crate::pos::text_range(range),
            crate::pos::text_size(new_len),
        )
    }

    pub fn insert_len(at: usize, new_len: usize) -> Self {
        Self::replace_len(at..at, new_len)
    }

    pub fn delta(&self) -> i64 {
        i64::from(u32::from(self.new_len)) - i64::from(u32::from(self.range.len()))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpliceMap {
    splices: Vec<Splice>,

    cum: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SpliceError {
    #[error("the edit ranges {first:?} and {second:?} overlap")]
    Overlap {
        first: Range<usize>,

        second: Range<usize>,
    },

    #[error("the edit range {range:?} is not inside the text of {len} bytes")]
    OutOfBounds { range: Range<usize>, len: usize },

    #[error("the edit boundary {offset} is inside a character")]
    NotCharBoundary { offset: usize },
}

fn usize_range(r: TextRange) -> Range<usize> {
    usize::from(r.start())..usize::from(r.end())
}

impl SpliceMap {
    pub fn new(splices: impl IntoIterator<Item = Splice>) -> Result<Self, SpliceError> {
        let mut splices: Vec<Splice> = splices.into_iter().collect();
        splices.sort_by_key(|s| (s.range.start(), s.range.end()));
        for w in splices.windows(2) {
            if w[0].range.end() > w[1].range.start() {
                return Err(SpliceError::Overlap {
                    first: usize_range(w[0].range),
                    second: usize_range(w[1].range),
                });
            }
        }
        let mut cum = Vec::with_capacity(splices.len() + 1);
        let mut total = 0i64;
        cum.push(0);
        for s in &splices {
            total += s.delta();
            cum.push(total);
        }
        Ok(Self { splices, cum })
    }

    pub fn splices(&self) -> &[Splice] {
        &self.splices
    }

    pub fn map_offset(&self, old: TextSize) -> Option<TextSize> {
        let idx = self.splices.partition_point(|s| s.range.start() <= old);
        if idx > 0 {
            let last = self.splices[idx - 1].range;
            if !last.is_empty() && old < last.end() {
                return None;
            }
        }
        let new = i64::from(u32::from(old)) + self.cum[idx];
        u32::try_from(new).ok().map(TextSize::new)
    }
}

pub fn apply_edits(src: &str, edits: &[TextEdit]) -> Result<(String, SpliceMap), SpliceError> {
    apply_splices(src, edits.iter().map(|e| (e.start..e.end, e.text.as_str())))
}

pub fn apply_splices<S: AsRef<str>>(
    src: &str,
    edits: impl IntoIterator<Item = (Range<usize>, S)>,
) -> Result<(String, SpliceMap), SpliceError> {
    let mut edits: Vec<(Range<usize>, S)> = edits.into_iter().collect();
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    for (r, _) in &edits {
        if r.start > r.end || r.end > src.len() {
            return Err(SpliceError::OutOfBounds {
                range: r.clone(),
                len: src.len(),
            });
        }
        for at in [r.start, r.end] {
            if !src.is_char_boundary(at) {
                return Err(SpliceError::NotCharBoundary { offset: at });
            }
        }
    }
    let map = SpliceMap::new(
        edits
            .iter()
            .map(|(r, t)| Splice::replace(r.clone(), t.as_ref())),
    )?;
    let extra: usize = edits.iter().map(|(_, t)| t.as_ref().len()).sum();
    let mut out = String::with_capacity(src.len() + extra);
    let mut pos = 0;
    for (r, t) in &edits {
        out.push_str(&src[pos..r.start]);
        out.push_str(t.as_ref());
        pos = r.end;
    }
    out.push_str(&src[pos..]);
    Ok((out, map))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommitCheck {
    pub new: Vec<usize>,

    pub resolved: Vec<usize>,
}

impl CommitCheck {
    pub fn is_ok(&self) -> bool {
        self.new.is_empty()
    }

    pub fn first_new(&self) -> Option<usize> {
        self.new.first().copied()
    }
}

pub fn check<K: Eq + Hash>(
    before: &[ErrorKey<K>],
    after: &[ErrorKey<K>],
    map: &SpliceMap,
) -> CommitCheck {
    let mut pending: HashMap<(&K, TextSize), Vec<usize>> = HashMap::new();
    let mut resolved = vec![false; before.len()];
    for (i, e) in before.iter().enumerate().rev() {
        match map.map_offset(e.offset) {
            Some(at) => pending.entry((&e.kind, at)).or_default().push(i),
            None => resolved[i] = true,
        }
    }
    let mut new = Vec::new();
    for (j, e) in after.iter().enumerate() {
        match pending.get_mut(&(&e.kind, e.offset)).and_then(Vec::pop) {
            Some(_) => {}
            None => new.push(j),
        }
    }
    for left in pending.into_values() {
        for i in left {
            resolved[i] = true;
        }
    }
    CommitCheck {
        new,
        resolved: (0..before.len()).filter(|&i| resolved[i]).collect(),
    }
}

pub fn introduces_error<K: Eq + Hash>(
    before: &[ErrorKey<K>],
    after: &[ErrorKey<K>],
    map: &SpliceMap,
) -> bool {
    !check(before, after, map).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at<K>(kind: K, offset: u32) -> ErrorKey<K> {
        ErrorKey::new(kind, TextSize::from(offset))
    }

    fn map(splices: &[Splice]) -> SpliceMap {
        SpliceMap::new(splices.iter().copied()).unwrap()
    }

    #[test]
    fn no_errors_no_problem() {
        let m = map(&[Splice::replace(0..3, "abcdef")]);
        assert!(check::<u8>(&[], &[], &m).is_ok());
    }

    #[test]
    fn an_error_in_a_clean_document_is_new() {
        let m = map(&[Splice::insert(3, "[")]);
        let r = check(&[], &[at(1u8, 3)], &m);
        assert_eq!(r.new, vec![0]);
        assert!(introduces_error(&[], &[at(1u8, 3)], &m));
    }

    #[test]
    fn fixing_one_error_and_adding_another_elsewhere_is_rejected() {
        let m = map(&[Splice::replace(4..6, "ok")]);
        let before = [at("syntax", 5), at("syntax", 40)];
        let after = [at("syntax", 20), at("syntax", 40)];
        let r = check(&before, &after, &m);
        assert_eq!(r.new, vec![0]);
        assert_eq!(r.resolved, vec![0]);
        assert!(!r.is_ok());
    }

    #[test]
    fn same_message_elsewhere_is_still_new() {
        let m = map(&[Splice::insert(0, "x")]);
        let r = check(
            &[at("unexpected `]`", 10)],
            &[at("unexpected `]`", 11), at("unexpected `]`", 0)],
            &m,
        );
        assert_eq!(r.new, vec![1]);
    }

    #[test]
    fn errors_after_the_edit_shift() {
        let m = map(&[Splice::replace(2..4, "longer text")]);
        let r = check(&[at(1, 10), at(2, 1)], &[at(2, 1), at(1, 19)], &m);
        assert!(r.is_ok());
        assert!(r.resolved.is_empty());

        let r = check(&[at(1, 10)], &[at(1, 10)], &m);
        assert_eq!(r.new, vec![0]);
        assert_eq!(r.resolved, vec![0]);
    }

    #[test]
    fn shrinking_edits_shift_back() {
        let m = map(&[Splice::delete(0..5)]);
        assert!(check(&[at(0, 8)], &[at(0, 3)], &m).is_ok());
    }

    #[test]
    fn an_error_in_inserted_text_is_new_even_where_an_old_one_was() {
        let m = map(&[Splice::replace(4..8, "@@@@")]);
        let r = check(&[at(1, 4)], &[at(1, 4)], &m);
        assert_eq!(r.new, vec![0]);
        assert_eq!(r.resolved, vec![0]);
    }

    #[test]
    fn insertion_at_an_error_moves_it() {
        let m = map(&[Splice::insert(4, "ab")]);
        assert!(check(&[at(1, 4)], &[at(1, 6)], &m).is_ok());
        assert!(!check(&[at(1, 4)], &[at(1, 4)], &m).is_ok());
    }

    #[test]
    fn an_error_at_the_end_of_a_replaced_range_survives() {
        let m = map(&[Splice::replace(5..6, "22")]);
        assert!(check(&[at(0, 0), at(1, 6)], &[at(0, 0), at(1, 7)], &m).is_ok());
    }

    #[test]
    fn kinds_must_match() {
        let m = map(&[]);
        let r = check(&[at(1, 3)], &[at(2, 3)], &m);
        assert_eq!(r.new, vec![0]);
        assert_eq!(r.resolved, vec![0]);
    }

    #[test]
    fn duplicates_are_counted() {
        let m = map(&[]);
        assert!(check(&[at(1, 3), at(1, 3)], &[at(1, 3), at(1, 3)], &m).is_ok());
        assert_eq!(check(&[at(1, 3)], &[at(1, 3), at(1, 3)], &m).new, vec![1]);
    }

    #[test]
    fn several_splices() {
        let m = map(&[
            Splice::insert(20, "x"),
            Splice::insert(2, "abc"),
            Splice::delete(10..12),
        ]);
        assert_eq!(m.map_offset(1.into()), Some(1.into()));
        assert_eq!(m.map_offset(2.into()), Some(5.into()));
        assert_eq!(m.map_offset(9.into()), Some(12.into()));
        assert_eq!(m.map_offset(10.into()), None);
        assert_eq!(m.map_offset(11.into()), None);
        assert_eq!(m.map_offset(12.into()), Some(13.into()));
        assert_eq!(m.map_offset(19.into()), Some(20.into()));
        assert_eq!(m.map_offset(20.into()), Some(22.into()));
    }

    #[test]
    fn insertion_next_to_a_replacement() {
        let m = map(&[Splice::replace(4..6, "x"), Splice::insert(4, "yy")]);
        assert_eq!(m.map_offset(4.into()), None);
        assert_eq!(m.map_offset(3.into()), Some(3.into()));
        assert_eq!(m.map_offset(6.into()), Some(7.into()));
    }

    #[test]
    fn overlap_is_refused() {
        assert!(matches!(
            SpliceMap::new([Splice::replace(0..5, ""), Splice::replace(4..6, "")]),
            Err(SpliceError::Overlap { .. })
        ));
        assert!(matches!(
            SpliceMap::new([Splice::replace(0..5, ""), Splice::insert(3, "a")]),
            Err(SpliceError::Overlap { .. })
        ));
        assert!(SpliceMap::new([Splice::replace(0..5, ""), Splice::replace(5..6, "")]).is_ok());
    }

    #[test]
    fn apply_checks_bounds() {
        assert!(matches!(
            apply_splices("abc", [(2..5, "x")]),
            Err(SpliceError::OutOfBounds { .. })
        ));
        assert!(matches!(
            apply_splices("é", [(1..1, "x")]),
            Err(SpliceError::NotCharBoundary { offset: 1 })
        ));
        let (text, _) = apply_splices("ab", [(1..1, "1"), (1..1, "2")]).unwrap();
        assert_eq!(text, "a12b");
    }

    #[test]
    fn apply_refuses_a_reversed_range() {
        let reversed = |start: usize, end: usize| std::ops::Range { start, end };
        let err = apply_splices("abcdef", [(reversed(3, 1), "X")]).unwrap_err();
        match err {
            SpliceError::OutOfBounds { range, len } => {
                assert_eq!((range.start, range.end), (3, 1));
                assert_eq!(len, 6);
            }
            other => panic!("expected OutOfBounds, got {other:?}"),
        }
        let err = apply_splices("abcdef", [(0..4, "X"), (reversed(5, 2), "Y")]).unwrap_err();
        assert!(matches!(
            err,
            SpliceError::OutOfBounds {
                range: std::ops::Range { start: 5, end: 2 },
                len: 6
            }
        ));
        assert!(apply_splices("abcdef", [(1..1, "X"), (reversed(3, 0), "Y")]).is_err());
    }

    fn next_rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn marker(i: usize) -> String {
        format!("\u{1}{i:04}\u{2}")
    }

    #[test]
    fn map_offset_agrees_with_a_marked_string_oracle() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for case in 0..250u64 {
            let n = (next_rng(&mut seed) % 31) as usize + 1;
            let src: String = (0..n)
                .map(|i| char::from(b'a' + ((i as u64 + case) % 26) as u8))
                .collect();

            let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
            let mut cursor = 0usize;
            while cursor < n {
                cursor += (next_rng(&mut seed) % 4) as usize;
                if cursor >= n {
                    break;
                }
                let start = cursor;
                let len = if next_rng(&mut seed).is_multiple_of(4) {
                    0
                } else {
                    1 + (next_rng(&mut seed) % 4) as usize
                };
                let end = (start + len).min(n);
                let rep_len = (next_rng(&mut seed) % 5) as usize;
                let rep: String = (0..rep_len)
                    .map(|j| char::from(b'A' + ((case as usize + j) % 26) as u8))
                    .collect();
                edits.push((start..end, rep));
                cursor = if end == start { start + 1 } else { end };
            }

            let (out, map) = apply_splices(&src, edits.iter().cloned()).unwrap();

            // Mark every old byte boundary with a fixed-width token that cannot
            // occur in the lowercase source or uppercase replacement text.
            let mut marked = String::new();
            for (i, ch) in src.chars().enumerate() {
                marked.push_str(&marker(i));
                marked.push(ch);
            }
            marked.push_str(&marker(n));
            let marked_edits: Vec<(std::ops::Range<usize>, String)> = edits
                .iter()
                .map(|(r, t)| (r.start * 7..r.end * 7, t.clone()))
                .collect();
            let (marked_out, _) = apply_splices(&marked, marked_edits).unwrap();

            // Decode the surviving markers back to plain offsets.
            let mut marked_offsets: Vec<Option<usize>> = vec![None; n + 1];
            let mut plain = 0usize;
            let mut at = 0usize;
            let mb = marked_out.as_bytes();
            while at < mb.len() {
                if mb[at] == 0x01
                    && at + 5 < mb.len()
                    && mb[at + 5] == 0x02
                    && mb[at + 1..at + 5].iter().all(u8::is_ascii_digit)
                {
                    let id: usize = marked_out[at + 1..at + 5].parse().unwrap();
                    if id <= n {
                        marked_offsets[id] = Some(plain);
                    }
                    at += 6;
                } else {
                    plain += 1;
                    at += 1;
                }
            }
            assert_eq!(plain, out.len());

            for (old, &want) in marked_offsets.iter().enumerate() {
                let got = map.map_offset(TextSize::from(old as u32)).map(usize::from);
                assert_eq!(
                    got, want,
                    "case {case}, old byte {old}, src {src:?}, edits {edits:?}, out {out:?}"
                );
                if let Some(at) = got {
                    assert!(out.is_char_boundary(at));
                    assert!(at <= out.len());
                }
            }
        }
    }

    #[test]
    fn apply_and_check_together() {
        let src = "{\"a\": @, \"b\": 1}";
        let (text, m) = apply_splices(src, [(6..7, "2")]).unwrap();
        assert_eq!(text, "{\"a\": 2, \"b\": 1}");
        assert!(check(&[at("junk", 6)], &[], &m).is_ok());
    }

    #[test]
    fn text_edits_apply_and_map() {
        let edits = [
            TextEdit::insert(1, "X"),
            TextEdit::replace_range(3..4, "YY"),
            TextEdit::delete(2, 3),
        ];
        assert_eq!(edits[1].range(), 3..4);
        let (text, m) = apply_edits("abcd", &edits).unwrap();
        assert_eq!(text, "aXbYY");
        assert_eq!(m.map_offset(4.into()), Some(5.into()));
        assert_eq!(
            Splice::replace_len(2..4, 5),
            Splice::new(crate::pos::text_range(2..4), 5.into())
        );
        assert_eq!(Splice::insert_len(3, 2).delta(), 2);
    }
}
