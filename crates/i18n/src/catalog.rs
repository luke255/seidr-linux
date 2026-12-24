//! One language's messages, as msgfmt packs them (a .mo file), and the rule that picks a plural form.
//!
//! Read here rather than through the C library's gettext, which gives English whenever the system lacks the reader's locale,
//! and needs the environment changed to find es_419 or to stop at English.

pub(crate) struct Catalog {
    data: &'static [u8],
    len: usize,
    originals: usize,
    translations: usize,
    rule: Rule,
    forms: usize,
}

impl Catalog {
    pub fn new(data: &'static [u8]) -> Result<Self, String> {
        let mut c = Self { data, len: 0, originals: 0, translations: 0, rule: Rule::Number(0), forms: 1 };
        if c.word(0) != Some(0x9504_12de) {
            return Err("not a little-endian .mo file".into());
        }
        let field = |at| c.word(at).ok_or("cut short");
        (c.len, c.originals, c.translations) = (field(8)?, field(12)?, field(16)?);
        // The first message, with no name, is the header.
        let header = c.string(c.translations, 0).ok_or("no header")?;
        let plural = header.lines().find_map(|l| l.strip_prefix("Plural-Forms:")).ok_or("no Plural-Forms")?;
        let part = |name| plural.split(';').find_map(|p| p.trim().strip_prefix(name)).ok_or("half a Plural-Forms");
        c.forms = part("nplurals=")?.trim().parse().map_err(|e| format!("nplurals: {e}"))?;
        c.rule = Rule::parse(part("plural=")?)?;
        Ok(c)
    }

    fn word(&self, at: usize) -> Option<usize> {
        let bytes = self.data.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
    }

    /// The `i`th string of the table at `table`: pairs of length and place.
    fn string(&self, table: usize, i: usize) -> Option<&'static str> {
        let (length, at) = (self.word(table + 8 * i)?, self.word(table + 8 * i + 4)?);
        std::str::from_utf8(self.data.get(at..at.checked_add(length)?)?).ok()
    }

    /// A message's forms: one, or as many as the language has. None if it's missing or was made from other English.
    pub fn get(&self, name: &str, english: &str) -> Option<std::str::Split<'static, char>> {
        // Sorted by "name\u{4}English", and \u{4} comes before anything in a name, so also by name.
        let (mut low, mut high) = (0, self.len);
        while low < high {
            let middle = usize::midpoint(low, high);
            let original = self.string(self.originals, middle)?;
            let (its_name, text) = original.split_once('\u{4}').unwrap_or(("", original));
            match its_name.cmp(name) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => {
                    let same = text.split('\0').next() == Some(english);
                    return same.then(|| self.string(self.translations, middle)).flatten().map(|t| t.split('\0'));
                }
            }
        }
        None
    }

    /// Which form goes with `n`.
    pub fn form(&self, n: u64) -> usize {
        usize::try_from(self.rule.at(n)).unwrap_or(0).min(self.forms - 1)
    }

    #[cfg(test)]
    pub fn forms(&self) -> usize {
        self.forms
    }
}

/// The C expression after `plural=`.
#[derive(Debug, PartialEq)]
enum Rule {
    N,
    Number(u64),
    Two(&'static str, Box<Rule>, Box<Rule>),
    If(Box<Rule>, Box<Rule>, Box<Rule>),
}

/// Loosest first; those in a row bind alike.
const OPERATORS: [&[&str]; 5] = [&["||"], &["&&"], &["==", "!="], &["<=", ">=", "<", ">"], &["%"]];

impl Rule {
    fn parse(text: &str) -> Result<Self, String> {
        let text: String = text.split_whitespace().collect();
        let mut rest = text.as_str();
        let rule = Self::choice(&mut rest)?;
        if rest.is_empty() { Ok(rule) } else { Err(format!("plural rule: what is {rest:?} in {text:?}?")) }
    }

    fn choice(rest: &mut &str) -> Result<Self, String> {
        let test = Self::binary(rest, 0)?;
        if !eat(rest, "?") {
            return Ok(test);
        }
        let yes = Self::choice(rest)?;
        if !eat(rest, ":") {
            return Err(format!("plural rule: no ':' at {rest:?}"));
        }
        Ok(Self::If(test.into(), yes.into(), Self::choice(rest)?.into()))
    }

    fn binary(rest: &mut &str, level: usize) -> Result<Self, String> {
        let Some(operators) = OPERATORS.get(level) else { return Self::value(rest) };
        let mut left = Self::binary(rest, level + 1)?;
        while let Some(operator) = operators.iter().find(|o| eat(rest, o)) {
            left = Self::Two(operator, left.into(), Self::binary(rest, level + 1)?.into());
        }
        Ok(left)
    }

    fn value(rest: &mut &str) -> Result<Self, String> {
        if eat(rest, "(") {
            let inside = Self::choice(rest)?;
            return if eat(rest, ")") { Ok(inside) } else { Err(format!("plural rule: no ')' at {rest:?}")) };
        }
        if eat(rest, "n") {
            return Ok(Self::N);
        }
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let (number, after) = rest.split_at(digits);
        *rest = after;
        number.parse().map(Self::Number).map_err(|_| format!("plural rule: no value at {after:?}"))
    }

    fn at(&self, n: u64) -> u64 {
        match self {
            Self::N => n,
            Self::Number(number) => *number,
            Self::If(test, yes, no) => if test.at(n) != 0 { yes } else { no }.at(n),
            Self::Two(operator, a, b) => {
                let (a, b) = (a.at(n), b.at(n));
                match *operator {
                    "||" => u64::from(a != 0 || b != 0),
                    "&&" => u64::from(a != 0 && b != 0),
                    "==" => u64::from(a == b),
                    "!=" => u64::from(a != b),
                    "<=" => u64::from(a <= b),
                    ">=" => u64::from(a >= b),
                    "<" => u64::from(a < b),
                    ">" => u64::from(a > b),
                    _ => a.checked_rem(b).unwrap_or(0),
                }
            }
        }
    }
}

fn eat(rest: &mut &str, token: &str) -> bool {
    rest.strip_prefix(token).map(|after| *rest = after).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_bind_as_in_c() {
        let at = |rule: &str, n| Rule::parse(rule).expect("a rule").at(n);
        assert_eq!(at("n%10==1 && n%100!=11 ? 0 : 1", 21), 0);
        assert_eq!(at("n%10==1 && n%100!=11 ? 0 : 1", 11), 1);
        assert_eq!(at("n==1 || n==2 && n==3", 1), 1);
        assert_eq!(at("(n==1 || n==2) && n==3", 1), 0);
        assert_eq!(at("n==0 ? 5 : n==1 ? 6 : 7", 1), 6);
        assert_eq!(at("(n != 1)", 1), 0);
        assert_eq!(at("n%0", 4), 0);
    }

    #[test]
    fn a_bad_rule_is_an_error() {
        for bad in ["", "n==", "(n", "n?1", "n n", "n&1", "m"] {
            assert!(Rule::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_damaged_file_is_an_error_not_a_crash() {
        let whole = crate::CATALOGS[0].1;
        for cut in [0, 3, 12, 19, 27, 200] {
            assert!(Catalog::new(&whole[..cut]).is_err(), "{cut}");
        }
    }
}
