use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

pub fn catch<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|p| {
        p.downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".into())
    })
}

#[derive(Default)]
pub struct Report {
    checked: usize,
    failures: BTreeMap<String, (usize, String)>,
}

impl Report {
    pub fn checked(&mut self) {
        self.checked += 1;
    }

    pub fn fail(&mut self, category: impl Into<String>, example: impl Into<String>) {
        let example = example.into();
        let slot = self
            .failures
            .entry(category.into())
            .or_insert_with(|| (0, example.clone()));
        slot.0 += 1;
        if example.len() < slot.1.len() {
            slot.1 = example;
        }
    }

    pub fn finish(self) {
        if self.failures.is_empty() {
            assert!(self.checked > 0, "checked nothing");
            return;
        }
        let total: usize = self.failures.values().map(|(n, _)| n).sum();
        let mut msg = format!(
            "{total} failure(s) in {} categories, {} checks:\n",
            self.failures.len(),
            self.checked
        );
        for (category, (count, example)) in &self.failures {
            let example: String = example.chars().take(400).collect();
            msg.push_str(&format!("{count:>6}  {category}\n        e.g. {example}\n"));
        }
        panic!("{msg}");
    }
}
