pub const DEFAULT_MAX_DEPTH: usize = 128;

pub const MAX_ERRORS: usize = 100;

pub fn exceeds_depth<'a, T: 'a, I>(
    root: &'a T,
    max_depth: usize,
    mut children: impl FnMut(&'a T) -> Option<I>,
) -> bool
where
    I: IntoIterator<Item = &'a T>,
{
    let mut stack: Vec<(&'a T, usize)> = vec![(root, 0)];
    while let Some((node, above)) = stack.pop() {
        if let Some(kids) = children(node) {
            let depth = above + 1;
            if depth > max_depth {
                return true;
            }
            stack.extend(kids.into_iter().map(|k| (k, depth)));
        }
    }
    false
}

pub fn depth<'a, T: 'a, I>(root: &'a T, mut children: impl FnMut(&'a T) -> Option<I>) -> usize
where
    I: IntoIterator<Item = &'a T>,
{
    let mut deepest = 0;
    let mut stack: Vec<(&'a T, usize)> = vec![(root, 0)];
    while let Some((node, above)) = stack.pop() {
        if let Some(kids) = children(node) {
            let d = above + 1;
            deepest = deepest.max(d);
            stack.extend(kids.into_iter().map(|k| (k, d)));
        }
    }
    deepest
}

#[cfg(test)]
mod tests {
    use super::*;

    enum V {
        Leaf,
        List(Vec<V>),
    }

    fn kids(v: &V) -> Option<&[V]> {
        match v {
            V::Leaf => None,
            V::List(items) => Some(items),
        }
    }

    fn nested(n: usize) -> V {
        let mut v = V::Leaf;
        for _ in 0..n {
            v = V::List(vec![v]);
        }
        v
    }

    #[test]
    fn deep_values_do_not_overflow() {
        let v = nested(200_000);
        assert!(exceeds_depth(&v, DEFAULT_MAX_DEPTH, kids));
        assert_eq!(depth(&v, kids), 200_000);

        let mut v = v;
        while let V::List(mut items) = v {
            v = items.pop().unwrap_or(V::Leaf);
        }
    }

    #[test]
    fn boundaries() {
        assert!(!exceeds_depth(&nested(128), 128, kids));
        assert!(exceeds_depth(&nested(129), 128, kids));
        assert_eq!(depth(&V::List(vec![]), kids), 1);
        assert_eq!(depth(&V::Leaf, kids), 0);
        let wide = V::List(vec![V::Leaf, nested(3), V::Leaf]);
        assert_eq!(depth(&wide, kids), 4);
    }
}
