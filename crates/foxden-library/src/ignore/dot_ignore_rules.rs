//! `DotIgnoreRules`: the rules of a `.ignore` file, matched the way
//! Jellyfin's `DotIgnoreIgnoreRule.CheckIgnoreRules` does with the .NET
//! `Ignore` library (a node-ignore port).
//!
//! - Lines are trimmed; empty lines dropped; `#` starts a comment, `!`
//!   re-includes, a trailing `/` matches directories only.
//! - Rules are tested against the whole path as given, case ignored, and
//!   the last matching rule wins (a re-included file stays included even
//!   when a rule matched its folder).
//! - A rule without an inner `/` matches any path segment; matching a
//!   folder segment matches everything below it. A rule with an inner or
//!   leading `/` matches from the path's first segment.
//! - A rule the library cannot turn into a .NET regex is skipped: we
//!   approximate that as a `\` before a letter that is no .NET escape, or
//!   a trailing `\`. Without any usable rule, everything is ignored.

/// Letters .NET regex accepts after `\`.
const REGEX_ESCAPE_LETTERS: &str = "aAbBcdDefGknpPrsStuvwWxzZ";

/// One pattern element.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Literal(char),
    /// `?`: one character.
    One,
    /// `*`: any run inside a segment.
    Run,
    /// `[...]`: one character in (or, negated, not in) the ranges.
    Class {
        ranges: Vec<CharRange>,
        negated: bool,
    },
}

/// An inclusive character range of a `[...]` class (`a-z`, or one `x`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CharRange {
    first: char,
    last: char,
}

/// A pattern segment: `**`, or tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    AnyDepth,
    Glob(Vec<Token>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    negated: bool,
    directory_only: bool,
    anchored: bool,
    segments: Vec<Segment>,
}

/// The parsed rules of one `.ignore` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DotIgnoreRules {
    rules: Vec<Rule>,
    /// Lines the library accepted (comments included).
    accepted: usize,
}

impl DotIgnoreRules {
    /// Parses a `.ignore` file's text (`\n`-separated lines).
    #[must_use]
    pub fn parse(content: &str) -> Self {
        let mut parsed = Self::default();
        for line in content
            .split('\n')
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if !is_valid(line) {
                continue;
            }
            parsed.accepted += 1;
            if let Some(rule) = parse_rule(line) {
                parsed.rules.push(rule);
            }
        }
        parsed
    }

    /// Whether `path` is ignored. A file with no usable rule (empty, blank
    /// or only invalid lines) ignores everything.
    #[must_use]
    pub fn is_ignored(&self, path: &str, is_directory: bool) -> bool {
        if self.accepted == 0 {
            return true;
        }
        let lowered = path.to_lowercase();
        let segments: Vec<&str> = lowered.split('/').filter(|part| !part.is_empty()).collect();
        let mut ignored = false;
        for rule in &self.rules {
            if rule_matches(rule, &segments, is_directory) {
                ignored = !rule.negated;
            }
        }
        ignored
    }
}

/// Whether the .NET regex the library builds from `line` would parse.
fn is_valid(line: &str) -> bool {
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            match characters.next() {
                None => return false,
                Some(next)
                    if next.is_ascii_alphabetic() && !REGEX_ESCAPE_LETTERS.contains(next) =>
                {
                    return false;
                }
                Some(_) => {}
            }
        }
    }
    true
}

fn parse_rule(line: &str) -> Option<Rule> {
    if line.starts_with('#') {
        return None;
    }
    let (negated, body) = match line.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (
            false,
            line.strip_prefix('\\')
                .filter(|rest| rest.starts_with(['#', '!']))
                .unwrap_or(line),
        ),
    };
    let (directory_only, body) = match body.strip_suffix('/') {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let anchored = body.contains('/');
    let body = body.strip_prefix('/').unwrap_or(body);
    if body.is_empty() {
        return None;
    }
    let lowered = body.to_lowercase();
    let segments = lowered
        .split('/')
        .map(|part| {
            if part == "**" {
                Segment::AnyDepth
            } else {
                Segment::Glob(tokens(part))
            }
        })
        .collect();
    Some(Rule {
        negated,
        directory_only,
        anchored,
        segments,
    })
}

fn tokens(segment: &str) -> Vec<Token> {
    let characters: Vec<char> = segment.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        index += 1;
        let token = match character {
            '\\' if index < characters.len() => {
                index += 1;
                Token::Literal(characters[index - 1])
            }
            '?' => Token::One,
            '*' => {
                while characters.get(index) == Some(&'*') {
                    index += 1;
                }
                Token::Run
            }
            '[' => match class(&characters[index..]) {
                Some((token, used)) => {
                    index += used;
                    token
                }
                None => Token::Literal('['),
            },
            other => Token::Literal(other),
        };
        tokens.push(token);
    }
    tokens
}

/// A `[...]` class after its `[`, and how many characters it used.
fn class(characters: &[char]) -> Option<(Token, usize)> {
    let negated = matches!(characters.first(), Some('!' | '^'));
    let mut index = usize::from(negated);
    let mut ranges = Vec::new();
    while let Some(&character) = characters.get(index) {
        if character == ']' && !ranges.is_empty() {
            return Some((Token::Class { ranges, negated }, index + 1));
        }
        if characters.get(index + 1) == Some(&'-')
            && characters.get(index + 2).is_some_and(|end| *end != ']')
        {
            ranges.push(CharRange {
                first: character,
                last: characters[index + 2],
            });
            index += 3;
        } else {
            ranges.push(CharRange {
                first: character,
                last: character,
            });
            index += 1;
        }
    }
    None
}

fn rule_matches(rule: &Rule, path: &[&str], is_directory: bool) -> bool {
    // A match that ends before the last segment matched a folder.
    let accepts = |end: usize| end < path.len() || !rule.directory_only || is_directory;
    if rule.anchored {
        return (1..=path.len())
            .any(|end| accepts(end) && segments_match(&rule.segments, &path[..end]));
    }
    path.iter()
        .enumerate()
        .any(|(index, segment)| accepts(index + 1) && segments_match(&rule.segments, &[segment]))
}

fn segments_match(pattern: &[Segment], path: &[&str]) -> bool {
    wildcard_match(
        pattern,
        path,
        |segment| matches!(segment, Segment::AnyDepth),
        |segment, name| match segment {
            Segment::Glob(tokens) => glob_matches(tokens, &name.chars().collect::<Vec<char>>()),
            Segment::AnyDepth => true,
        },
    )
}

fn glob_matches(tokens: &[Token], text: &[char]) -> bool {
    wildcard_match(
        tokens,
        text,
        |token| matches!(token, Token::Run),
        |token, character| token_accepts(token, *character),
    )
}

/// Whether `pattern` matches all of `text`, where an item `is_run` stands
/// for any number of text items and every other one for one item it
/// `accepts`. Backtracking only to the last run keeps this linear in
/// practice and quadratic at worst: trying every split at every run
/// (`*a*a*a*a*b` against a long name of `a`s) is exponential, and these
/// patterns come from `.ignore` files in the media folders.
fn wildcard_match<P, T>(
    pattern: &[P],
    text: &[T],
    is_run: impl Fn(&P) -> bool,
    accepts: impl Fn(&P, &T) -> bool,
) -> bool {
    let (mut at_pattern, mut at_text) = (0, 0);
    // After the last run: where the pattern goes on, and the text it was
    // last tried from.
    let mut last_run: Option<(usize, usize)> = None;
    while at_text < text.len() {
        match pattern.get(at_pattern) {
            Some(item) if is_run(item) => {
                at_pattern += 1;
                last_run = Some((at_pattern, at_text));
            }
            Some(item) if accepts(item, &text[at_text]) => {
                at_pattern += 1;
                at_text += 1;
            }
            _ => match last_run {
                Some((resume, tried_from)) => {
                    at_pattern = resume;
                    at_text = tried_from + 1;
                    last_run = Some((resume, at_text));
                }
                None => return false,
            },
        }
    }
    pattern[at_pattern..].iter().all(is_run)
}

fn token_accepts(token: &Token, character: char) -> bool {
    match token {
        Token::Literal(expected) => *expected == character,
        Token::One | Token::Run => true,
        Token::Class { ranges, negated } => {
            ranges
                .iter()
                .any(|range| (range.first..=range.last).contains(&character))
                != *negated
        }
    }
}
