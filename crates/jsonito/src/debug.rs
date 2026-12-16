use crate::syntax::SyntaxTree;

pub fn dump(tree: &SyntaxTree) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for ev in tree.root().preorder_with_tokens() {
        match ev {
            rowan::WalkEvent::Enter(el) => {
                out.push_str(&"  ".repeat(depth));
                match &el {
                    rowan::NodeOrToken::Node(n) => {
                        out.push_str(&format!("{:?}@{:?}\n", n.kind(), n.text_range()));
                    }
                    rowan::NodeOrToken::Token(t) => {
                        out.push_str(&format!(
                            "{:?}@{:?} {:?}\n",
                            t.kind(),
                            t.text_range(),
                            t.text()
                        ));
                    }
                }
                depth += 1;
            }
            rowan::WalkEvent::Leave(_) => depth -= 1,
        }
    }
    out
}
