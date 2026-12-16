use crate::scripting::args::Methods;
use crate::scripting::codec;
use globset::{Glob, GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Result<T> = mlua::Result<T>;

#[derive(Clone, Copy, PartialEq)]
pub enum Match {
    Name,

    Path,
}

#[derive(Clone)]
enum Pattern {
    Glob { matcher: GlobMatcher, target: Match },

    NoExt,
}

impl Pattern {
    fn no_ext() -> Self {
        Pattern::NoExt
    }

    fn new(pattern: &str, target: Match) -> Result<Self> {
        if pattern.is_empty() {
            return Err(mlua::Error::runtime("empty glob pattern"));
        }

        let matcher = GlobBuilder::new(pattern)
            .literal_separator(target == Match::Path)
            .build()
            .map(|g: Glob| g.compile_matcher())
            .map_err(|e| mlua::Error::runtime(format!("invalid glob pattern {pattern:?}: {e}")))?;
        Ok(Pattern::Glob { matcher, target })
    }

    fn is_match(&self, path: &str, name: &str) -> bool {
        match self {
            Pattern::Glob { matcher, target } => match target {
                Match::Name => matcher.is_match(name),
                Match::Path => matcher.is_match(path),
            },
            Pattern::NoExt => Path::new(name).extension().is_none(),
        }
    }
}

#[derive(Clone, Default)]
struct Clause {
    patterns: Vec<Pattern>,
}

impl Clause {
    fn is_match(&self, path: &str, name: &str) -> bool {
        self.patterns.iter().any(|p| p.is_match(path, name))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
}

impl Kind {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "file" | "f" => Ok(Kind::File),
            "dir" | "directory" | "d" => Ok(Kind::Dir),
            "symlink" | "link" | "l" => Ok(Kind::Symlink),
            other => Err(mlua::Error::runtime(format!(
                "unknown type {other:?}: expected \"file\", \"dir\" or \"symlink\""
            ))),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum SortKey {
    Path,
    Name,
    Size,

    Modified,
}

impl SortKey {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "path" => Ok(SortKey::Path),
            "name" => Ok(SortKey::Name),
            "size" => Ok(SortKey::Size),
            "mtime" | "modified" => Ok(SortKey::Modified),
            other => Err(mlua::Error::runtime(format!(
                "unknown sort key {other:?}: expected \"path\", \"name\", \"size\" or \"mtime\""
            ))),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Restrictions {
    pub skip_hidden: bool,

    pub use_ignore_files: bool,
}

impl Default for Restrictions {
    fn default() -> Self {
        Self {
            skip_hidden: true,
            use_ignore_files: true,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct DepthBound {
    pub min: Option<usize>,
    pub max: Option<usize>,
}

impl DepthBound {
    fn contains(&self, depth: usize) -> bool {
        self.min.is_none_or(|m| depth >= m) && self.max.is_none_or(|m| depth <= m)
    }
}

#[derive(Default)]
pub struct FinderState {
    clauses: Vec<Clause>,

    excludes: Clause,

    kinds: Vec<Kind>,
    depth: DepthBound,
    pub restrictions: Restrictions,
    sort: Option<SortKey>,
    limit: Option<usize>,

    follow: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Need {
    All,

    One,
}

pub struct Hit {
    pub path: String,

    real: PathBuf,
}

pub type Renderer = std::sync::Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;

pub trait Source {
    fn start(&self) -> PathBuf;

    fn renderer(&self) -> Renderer;

    fn always_follow(&self) -> bool {
        false
    }
}

pub struct Finder<S> {
    pub source: Rc<S>,
    pub state: Rc<RefCell<FinderState>>,
}

impl<S> Clone for Finder<S> {
    fn clone(&self) -> Self {
        Self {
            source: Rc::clone(&self.source),
            state: Rc::clone(&self.state),
        }
    }
}

impl<S: Source> Finder<S> {
    pub fn new(source: S) -> Self {
        Self {
            source: Rc::new(source),
            state: Rc::new(RefCell::new(FinderState::default())),
        }
    }

    pub fn push_clause(&self, patterns: &[String], target: Match) -> Result<()> {
        let mut clause = Clause::default();
        for p in patterns {
            clause.patterns.push(Pattern::new(p, target)?);
        }
        if !clause.patterns.is_empty() {
            self.state.borrow_mut().clauses.push(clause);
        }
        Ok(())
    }

    pub fn push_ext_clause(&self, exts: &[String]) -> Result<()> {
        let mut clause = Clause::default();
        for e in exts {
            let e = e.trim_start_matches('.');
            clause.patterns.push(if e.is_empty() {
                Pattern::no_ext()
            } else {
                Pattern::new(&format!("*.{e}"), Match::Name)?
            });
        }
        if !clause.patterns.is_empty() {
            self.state.borrow_mut().clauses.push(clause);
        }
        Ok(())
    }

    pub fn push_exclude(&self, patterns: &[String], target: Match) -> Result<()> {
        let mut state = self.state.borrow_mut();
        for p in patterns {
            state.excludes.patterns.push(Pattern::new(p, target)?);
        }
        Ok(())
    }

    pub fn push_kind(&self, kind: Kind) {
        let mut state = self.state.borrow_mut();
        if !state.kinds.contains(&kind) {
            state.kinds.push(kind);
        }
    }

    pub fn set_depth(&self, depth: DepthBound) {
        self.state.borrow_mut().depth = depth;
    }

    pub fn set_sort(&self, key: SortKey) {
        self.state.borrow_mut().sort = Some(key);
    }

    pub fn set_limit(&self, n: usize) {
        self.state.borrow_mut().limit = Some(n);
    }

    pub fn set_follow(&self, yes: bool) {
        self.state.borrow_mut().follow = yes;
    }

    pub fn find(&self) -> Result<Vec<Hit>> {
        self.run(Need::All)
    }

    pub fn count(&self) -> Result<usize> {
        Ok(self.run(Need::All)?.len())
    }

    pub fn any(&self) -> Result<bool> {
        Ok(!self.run(Need::One)?.is_empty())
    }

    pub fn grep(&self, pattern: &str) -> Result<Vec<GrepMatch>> {
        let limit = self.state.borrow().limit;
        let hits = self.run_unlimited()?;
        grep(&hits, pattern, GrepNeed::Lines, limit)
    }

    pub fn grep_files(&self, pattern: &str) -> Result<Vec<String>> {
        let limit = self.state.borrow().limit;
        let hits = self.run_unlimited()?;
        Ok(grep(&hits, pattern, GrepNeed::FirstPerFile, limit)?
            .into_iter()
            .map(|m| m.path)
            .collect())
    }

    fn run_unlimited(&self) -> Result<Vec<Hit>> {
        let saved = {
            let mut s = self.state.borrow_mut();
            s.limit.take()
        };
        let hits = self.run(Need::All);
        self.state.borrow_mut().limit = saved;
        hits
    }

    fn run(&self, need: Need) -> Result<Vec<Hit>> {
        let (clauses, excludes, kinds, depth, restrictions, sort, limit, follow) = {
            let s = self.state.borrow();
            (
                s.clauses.clone(),
                s.excludes.clone(),
                s.kinds.clone(),
                s.depth,
                s.restrictions,
                s.sort,
                s.limit,
                s.follow,
            )
        };

        let start = self.source.start();
        let render = self.source.renderer();

        if !start.is_dir() {
            let shown = render(&start).unwrap_or_default();
            return Err(mlua::Error::runtime(format!(
                "finder: {}: no such directory",
                if shown.is_empty() { "." } else { &shown }
            )));
        }
        let mut builder = WalkBuilder::new(&start);
        builder
            .hidden(restrictions.skip_hidden)
            .parents(restrictions.use_ignore_files)
            .ignore(restrictions.use_ignore_files)
            .git_ignore(restrictions.use_ignore_files)
            .git_global(restrictions.use_ignore_files)
            .git_exclude(restrictions.use_ignore_files)
            .require_git(false)
            .follow_links(follow || self.source.always_follow())
            .max_depth(depth.max);

        {
            let excludes = excludes.clone();
            let render = render.clone();
            builder.filter_entry(move |entry| {
                if entry.depth() == 0 {
                    return true;
                }

                let Some(rendered) = render(entry.path()) else {
                    return false;
                };

                let name = entry.file_name().to_string_lossy();
                excludes.patterns.is_empty() || !excludes.is_match(&rendered, &name)
            });
        }

        let mut hits: Vec<Hit> = Vec::new();
        let walk = builder.build();
        for entry in walk {
            let Ok(entry) = entry else { continue };
            let depth_of = entry.depth();

            if depth_of == 0 {
                continue;
            }
            let path = entry.path();
            let Some(rendered) = render(path) else {
                continue;
            };
            let name = entry.file_name().to_string_lossy();

            if !depth.contains(depth_of) {
                continue;
            }
            if !kinds.is_empty() {
                let ft = entry.file_type();
                let is_link = ft.is_some_and(|t| t.is_symlink());

                let resolved = if is_link {
                    std::fs::metadata(path).ok().map(|m| m.file_type())
                } else {
                    ft
                };
                let matches_kind = kinds.iter().any(|k| match k {
                    Kind::File => resolved.is_some_and(|t| t.is_file()),
                    Kind::Dir => resolved.is_some_and(|t| t.is_dir()),
                    Kind::Symlink => is_link,
                });
                if !matches_kind {
                    continue;
                }
            }
            if !clauses.iter().all(|c| c.is_match(&rendered, &name)) {
                continue;
            }

            hits.push(Hit {
                path: rendered,
                real: path.to_path_buf(),
            });

            if need == Need::One {
                return Ok(hits);
            }

            if sort.is_none() && limit.is_some_and(|n| hits.len() >= n) {
                break;
            }
        }

        sort_hits(&mut hits, sort);
        if let Some(n) = limit {
            hits.truncate(n);
        }
        Ok(hits)
    }
}

fn sort_hits(hits: &mut [Hit], sort: Option<SortKey>) {
    match sort {
        None | Some(SortKey::Path) => hits.sort_by(|a, b| a.path.cmp(&b.path)),
        Some(SortKey::Name) => hits.sort_by(|a, b| {
            let an = Path::new(&a.path)
                .file_name()
                .unwrap_or_default()
                .to_owned();
            let bn = Path::new(&b.path)
                .file_name()
                .unwrap_or_default()
                .to_owned();
            an.cmp(&bn).then_with(|| a.path.cmp(&b.path))
        }),
        Some(SortKey::Size) => hits.sort_by(|a, b| {
            let size = |h: &Hit| std::fs::metadata(&h.real).map(|m| m.len()).unwrap_or(0);
            size(a).cmp(&size(b)).then_with(|| a.path.cmp(&b.path))
        }),
        Some(SortKey::Modified) => hits.sort_by(|a, b| {
            let mtime = |h: &Hit| std::fs::metadata(&h.real).and_then(|m| m.modified()).ok();

            match (mtime(a), mtime(b)) {
                (Some(x), Some(y)) => y.cmp(&x).then_with(|| a.path.cmp(&b.path)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => a.path.cmp(&b.path),
            }
        }),
    }
}

pub fn depth_arg(n: i64) -> Result<usize> {
    usize::try_from(n)
        .map_err(|_| mlua::Error::runtime(format!("depth must be non-negative, got {n}")))
}

pub struct GrepMatch {
    pub path: String,

    pub line: u64,

    pub text: String,

    pub captures: Vec<(String, String)>,
}

#[derive(Clone, Copy, PartialEq)]
enum GrepNeed {
    Lines,

    FirstPerFile,
}

fn grep(
    hits: &[Hit],
    pattern: &str,
    need: GrepNeed,
    limit: Option<usize>,
) -> Result<Vec<GrepMatch>> {
    use grep_regex::RegexMatcher;
    use grep_searcher::sinks::UTF8;
    use grep_searcher::{BinaryDetection, SearcherBuilder};

    let matcher = RegexMatcher::new_line_matcher(pattern)
        .map_err(|e| mlua::Error::runtime(format!("grep: invalid pattern {pattern:?}: {e}")))?;

    let groups = match regex::Regex::new(pattern) {
        Ok(re) if re.captures_len() > 1 => Some(re),

        _ => None,
    };

    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        .binary_detection(BinaryDetection::quit(0))
        .build();

    let mut out: Vec<GrepMatch> = Vec::new();
    for hit in hits {
        if limit.is_some_and(|n| out.len() >= n) {
            break;
        }

        if !hit.real.is_file() {
            continue;
        }

        let mut file_matches: Vec<GrepMatch> = Vec::new();
        let remaining = limit.map(|n| n.saturating_sub(out.len()));
        let path = hit.path.clone();
        let result = searcher.search_path(
            &matcher,
            &hit.real,
            UTF8(|line_number, text| {
                file_matches.push(GrepMatch {
                    path: path.clone(),
                    line: line_number,
                    text: text.trim_end_matches(['\n', '\r']).to_string(),
                    captures: Vec::new(),
                });

                if need == GrepNeed::FirstPerFile {
                    return Ok(false);
                }
                Ok(remaining.is_none_or(|n| file_matches.len() < n))
            }),
        );

        if result.is_err() {
            continue;
        }

        if let Some(re) = &groups {
            for m in &mut file_matches {
                m.captures = capture_pairs(re, &m.text);
            }
        }
        out.append(&mut file_matches);
    }

    if let Some(n) = limit {
        out.truncate(n);
    }
    Ok(out)
}

fn capture_pairs(re: &regex::Regex, text: &str) -> Vec<(String, String)> {
    let Some(caps) = re.captures(text) else {
        return Vec::new();
    };
    let mut pairs = Vec::new();

    for (i, group) in caps.iter().enumerate() {
        let Some(m) = group else { continue };
        pairs.push((i.to_string(), m.as_str().to_string()));
    }
    for name in re.capture_names().flatten() {
        if let Some(m) = caps.name(name) {
            pairs.push((name.to_string(), m.as_str().to_string()));
        }
    }
    pairs
}

pub(crate) fn add_methods<T, S, M>(methods: &mut Methods<'_, M>, project: fn(&T) -> &Finder<S>)
where
    T: Clone + mlua::UserData + 'static,
    S: Source + 'static,
    M: mlua::UserDataMethods<T>,
{
    add_common_methods(methods, project);
}

pub(crate) fn add_methods_with_follow<T, S, M>(
    methods: &mut Methods<'_, M>,
    project: fn(&T) -> &Finder<S>,
) where
    T: Clone + mlua::UserData + 'static,
    S: Source + 'static,
    M: mlua::UserDataMethods<T>,
{
    add_common_methods(methods, project);
    methods.add_method("follow", move |_, t, ()| {
        project(t).set_follow(true);
        Ok(t.clone())
    });

    methods.add_method("grep", move |lua, t, pattern: String| {
        let matches = project(t).grep(&pattern)?;
        let out = codec::array(lua, lua.create_table_with_capacity(matches.len(), 0)?);
        for m in matches {
            let row = lua.create_table()?;
            row.set("path", m.path)?;
            row.set("line", m.line)?;
            row.set("text", m.text)?;

            let caps = lua.create_table()?;
            for (key, value) in m.captures {
                match key.parse::<i64>() {
                    Ok(i) => caps.set(i, value)?,
                    Err(_) => caps.set(key, value)?,
                }
            }
            row.set("captures", caps)?;
            out.push(row)?;
        }
        Ok(out)
    });

    methods.add_method("grep_files", move |_, t, pattern: String| {
        project(t).grep_files(&pattern).map(codec::Array)
    });
}

fn add_common_methods<T, S, M>(methods: &mut Methods<'_, M>, project: fn(&T) -> &Finder<S>)
where
    T: Clone + mlua::UserData + 'static,
    S: Source + 'static,
    M: mlua::UserDataMethods<T>,
{
    methods.add_method("name", move |_, t, patterns: mlua::Variadic<String>| {
        project(t).push_clause(&patterns, Match::Name)?;
        Ok(t.clone())
    });
    methods.add_method("path", move |_, t, patterns: mlua::Variadic<String>| {
        project(t).push_clause(&patterns, Match::Path)?;
        Ok(t.clone())
    });

    methods.add_method("ext", move |_, t, exts: mlua::Variadic<String>| {
        project(t).push_ext_clause(&exts)?;
        Ok(t.clone())
    });

    methods.add_method("exclude", move |_, t, patterns: mlua::Variadic<String>| {
        for p in patterns.iter() {
            let target = if p.contains('/') {
                Match::Path
            } else {
                Match::Name
            };
            project(t).push_exclude(std::slice::from_ref(p), target)?;
        }
        Ok(t.clone())
    });

    methods.add_method("files", move |_, t, ()| {
        project(t).push_kind(Kind::File);
        Ok(t.clone())
    });
    methods.add_method("dirs", move |_, t, ()| {
        project(t).push_kind(Kind::Dir);
        Ok(t.clone())
    });
    methods.add_method("type", move |_, t, kinds: mlua::Variadic<String>| {
        for k in kinds.iter() {
            project(t).push_kind(Kind::parse(k)?);
        }
        Ok(t.clone())
    });

    methods.add_method("depth", move |_, t, (min, max): (i64, Option<i64>)| {
        let min = depth_arg(min)?;
        let max = match max {
            Some(m) => Some(depth_arg(m)?),

            None => Some(min),
        };
        project(t).set_depth(DepthBound {
            min: Some(min),
            max,
        });
        Ok(t.clone())
    });
    methods.add_method("min_depth", move |_, t, n: i64| {
        let n = depth_arg(n)?;
        let f = project(t);
        let mut d = f.state.borrow().depth;
        d.min = Some(n);
        f.set_depth(d);
        Ok(t.clone())
    });
    methods.add_method("max_depth", move |_, t, n: i64| {
        let n = depth_arg(n)?;
        let f = project(t);
        let mut d = f.state.borrow().depth;
        d.max = Some(n);
        f.set_depth(d);
        Ok(t.clone())
    });

    methods.add_method("hidden", move |_, t, ()| {
        project(t).state.borrow_mut().restrictions.skip_hidden = false;
        Ok(t.clone())
    });
    methods.add_method("no_ignore", move |_, t, ()| {
        project(t).state.borrow_mut().restrictions.use_ignore_files = false;
        Ok(t.clone())
    });
    methods.add_method("unrestricted", move |_, t, ()| {
        let f = project(t);
        let mut state = f.state.borrow_mut();
        state.restrictions.skip_hidden = false;
        state.restrictions.use_ignore_files = false;
        drop(state);
        Ok(t.clone())
    });

    methods.add_method("sort", move |_, t, key: String| {
        project(t).set_sort(SortKey::parse(&key)?);
        Ok(t.clone())
    });
    methods.add_method("limit", move |_, t, n: i64| {
        let n = usize::try_from(n)
            .map_err(|_| mlua::Error::runtime(format!("limit must be non-negative, got {n}")))?;
        project(t).set_limit(n);
        Ok(t.clone())
    });

    methods.add_method("find", move |_, t, ()| {
        Ok(codec::Array(
            project(t)
                .find()?
                .into_iter()
                .map(|h| h.path)
                .collect::<Vec<_>>(),
        ))
    });
    methods.add_method("count", move |_, t, ()| project(t).count());
    methods.add_method("any", move |_, t, ()| project(t).any());
}
