//! Bash patterns: `*`, `?`, `[...]` and the extended forms such as `@(a|b)`.
//!
//! Matching keeps the set of positions that can be reached, so it takes
//! bounded time whatever the pattern looks like.

#[derive(Debug, Clone)]
enum Node {
    Char(char),
    Any,
    Star,
    Class { negated: bool, items: Vec<ClassItem> },
    Group { kind: char, choices: Vec<Vec<Node>> },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Range(char, char),
    Named(String),
}

#[derive(Debug, Clone)]
pub struct Pattern {
    nodes: Vec<Node>,
    ignore_case: bool,
}

impl Pattern {
    /// A backslash makes the next character plain text.
    pub fn new(text: &str, extended: bool, ignore_case: bool) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let mut position = 0;
        let nodes = parse(&chars, &mut position, extended, false);
        Pattern { nodes, ignore_case }
    }

    /// Whether the pattern can match more than one text.
    pub fn is_magic(&self) -> bool {
        self.nodes.iter().any(|node| !matches!(node, Node::Char(_)))
    }

    /// The only text this pattern matches, unless it is magic.
    pub fn plain(&self) -> Option<String> {
        self.nodes.iter().map(|node| if let Node::Char(c) = node { Some(*c) } else { None }).collect()
    }

    pub fn starts_with_dot(&self) -> bool {
        matches!(self.nodes.first(), Some(Node::Char('.')))
    }

    pub fn matches(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        self.ends(&chars, 0)[chars.len()]
    }

    /// For every position, whether a match that starts at `start` can end
    /// there.
    pub fn ends(&self, text: &[char], start: usize) -> Vec<bool> {
        let mut reached = vec![false; text.len() + 1];
        reached[start] = true;
        walk(&self.nodes, text, reached, self.ignore_case)
    }
}

fn parse(chars: &[char], position: &mut usize, extended: bool, in_group: bool) -> Vec<Node> {
    let mut nodes = Vec::new();
    while let Some(&c) = chars.get(*position) {
        if in_group && (c == '|' || c == ')') {
            break;
        }
        if extended && "?*+@!".contains(c) && chars.get(*position + 1) == Some(&'(') {
            let start = *position;
            *position += 2;
            let mut choices = Vec::new();
            loop {
                choices.push(parse(chars, position, extended, true));
                *position += 1;
                if chars.get(*position - 1) != Some(&'|') {
                    break;
                }
            }
            if chars.get(*position - 1) == Some(&')') {
                nodes.push(Node::Group { kind: c, choices });
                continue;
            }
            *position = start;
        }
        *position += 1;
        match c {
            '\\' => {
                nodes.push(Node::Char(chars.get(*position).copied().unwrap_or('\\')));
                *position += 1;
            }
            '?' => nodes.push(Node::Any),
            '*' => {
                if !matches!(nodes.last(), Some(Node::Star)) {
                    nodes.push(Node::Star);
                }
            }
            '[' => match class(chars, *position) {
                Some((node, end)) => {
                    nodes.push(node);
                    *position = end;
                }
                None => nodes.push(Node::Char('[')),
            },
            _ => nodes.push(Node::Char(c)),
        }
    }
    nodes
}

fn class(chars: &[char], mut position: usize) -> Option<(Node, usize)> {
    let negated = matches!(chars.get(position), Some('!' | '^'));
    position += usize::from(negated);
    let mut items = Vec::new();
    let mut first = true;
    loop {
        let c = *chars.get(position)?;
        if c == ']' && !first {
            return Some((Node::Class { negated, items }, position + 1));
        }
        first = false;
        if c == '[' && chars.get(position + 1) == Some(&':') {
            let rest = &chars[position + 2..];
            if let Some(end) = rest.windows(2).position(|pair| pair == [':', ']']) {
                items.push(ClassItem::Named(rest[..end].iter().collect()));
                position += end + 4;
                continue;
            }
        }
        let low = class_char(chars, &mut position)?;
        if chars.get(position) == Some(&'-') && chars.get(position + 1).is_some_and(|c| *c != ']') {
            position += 1;
            items.push(ClassItem::Range(low, class_char(chars, &mut position)?));
        } else {
            items.push(ClassItem::Range(low, low));
        }
    }
}

fn class_char(chars: &[char], position: &mut usize) -> Option<char> {
    if chars.get(*position) == Some(&'\\') {
        *position += 1;
    }
    *position += 1;
    chars.get(*position - 1).copied()
}

fn named(name: &str, c: char) -> bool {
    match name {
        "alpha" => c.is_alphabetic(),
        "digit" => c.is_ascii_digit(),
        "alnum" => c.is_alphanumeric(),
        "upper" => c.is_uppercase(),
        "lower" => c.is_lowercase(),
        "space" => c.is_whitespace(),
        "blank" => c == ' ' || c == '\t',
        "punct" => c.is_ascii_punctuation(),
        "cntrl" => c.is_control(),
        "print" => !c.is_control(),
        "graph" => !c.is_control() && !c.is_whitespace(),
        "xdigit" => c.is_ascii_hexdigit(),
        "word" => c.is_alphanumeric() || c == '_',
        _ => false,
    }
}

fn other_case(c: char) -> char {
    let changed = if c.is_uppercase() { c.to_lowercase().next() } else { c.to_uppercase().next() };
    changed.unwrap_or(c)
}

fn accepts(node: &Node, c: char) -> bool {
    match node {
        Node::Char(wanted) => *wanted == c,
        Node::Any => true,
        Node::Class { negated, items } => {
            let inside = items.iter().any(|item| match item {
                ClassItem::Range(low, high) => (*low..=*high).contains(&c),
                ClassItem::Named(name) => named(name, c),
            });
            inside != *negated
        }
        Node::Star | Node::Group { .. } => false,
    }
}

fn walk(nodes: &[Node], text: &[char], mut reached: Vec<bool>, ignore_case: bool) -> Vec<bool> {
    for node in nodes {
        if !reached.contains(&true) {
            break;
        }
        reached = match node {
            Node::Star => {
                let mut seen = false;
                reached
                    .iter()
                    .map(|here| {
                        seen |= *here;
                        seen
                    })
                    .collect()
            }
            Node::Group { kind, choices } => group(*kind, choices, text, reached, ignore_case),
            _ => {
                let mut next = vec![false; reached.len()];
                for (i, c) in text.iter().enumerate() {
                    next[i + 1] =
                        reached[i] && (accepts(node, *c) || (ignore_case && accepts(node, other_case(*c))));
                }
                next
            }
        };
    }
    reached
}

fn group(
    kind: char,
    choices: &[Vec<Node>],
    text: &[char],
    reached: Vec<bool>,
    ignore_case: bool,
) -> Vec<bool> {
    let merge = |into: &mut Vec<bool>, from: &[bool]| {
        let mut changed = false;
        for (a, b) in into.iter_mut().zip(from) {
            changed |= *b && !*a;
            *a |= *b;
        }
        changed
    };
    let once = |from: &[bool]| {
        let mut result = vec![false; from.len()];
        for choice in choices {
            merge(&mut result, &walk(choice, text, from.to_vec(), ignore_case));
        }
        result
    };
    match kind {
        '@' => once(&reached),
        '?' => {
            let mut result = once(&reached);
            merge(&mut result, &reached);
            result
        }
        '!' => {
            let mut result = vec![false; reached.len()];
            for start in (0..reached.len()).filter(|i| reached[*i]) {
                let mut single = vec![false; reached.len()];
                single[start] = true;
                let matched = once(&single);
                for end in start..reached.len() {
                    result[end] |= !matched[end];
                }
            }
            result
        }
        _ => {
            let mut result = if kind == '*' { reached.clone() } else { vec![false; reached.len()] };
            let mut from = reached;
            loop {
                from = once(&from);
                if !merge(&mut result, &from) {
                    return result;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Pattern;

    fn matches(pattern: &str, text: &str) -> bool {
        Pattern::new(pattern, true, false).matches(text)
    }

    #[test]
    fn matches_like_bash() {
        for (pattern, text, expected) in [
            ("*", "", true),
            ("a*c", "abbbc", true),
            ("a?c", "ac", false),
            ("[a-c]x", "bx", true),
            ("[!a-c]x", "bx", false),
            ("[]]", "]", true),
            ("[[:digit:]]*", "7up", true),
            ("[", "[", true),
            ("\\*", "*", true),
            ("\\*", "a", false),
            ("@(foo|bar)", "bar", true),
            ("!(foo|bar)", "bar", false),
            ("!(foo|bar)", "baz", true),
            ("+(ab)", "ababab", true),
            ("+(ab)", "", false),
            ("*(ab|c)d", "abcabd", true),
            ("*.@(jpg|png)", "a.b.png", true),
        ] {
            assert_eq!(matches(pattern, text), expected, "{pattern} {text}");
        }
    }

    #[test]
    fn many_stars_take_bounded_time() {
        assert!(!matches(&"*a".repeat(40), &"a".repeat(39)));
        assert!(!matches("+(a|aa|aaa)b", &"a".repeat(2000)));
    }
}
