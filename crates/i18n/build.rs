//! Turns `po/` into what the crate looks up: a Rust item for every string, so a wrong name or placeholder doesn't compile,
//! and each language's messages, checked and packed by msgfmt.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[derive(Default)]
struct Entry {
    name: String,
    english: String,
    plural: Option<String>,
    about: Vec<String>,
}

fn main() {
    let po = Path::new("../../po");
    let out = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    println!("cargo:rerun-if-changed={}", po.display());

    let entries = read(&fs::read_to_string(po.join("seidr.pot")).expect("po/seidr.pot"));
    assert!(!entries.is_empty(), "po/seidr.pot has no strings");
    fs::write(Path::new(&out).join("messages.rs"), messages(&entries)).expect("writing messages.rs");

    let mut table = String::from("pub(crate) static CATALOGS: &[(&str, &[u8])] = &[\n");
    for language in fs::read_to_string(po.join("LINGUAS")).expect("po/LINGUAS").split_whitespace() {
        let mo = Path::new(&out).join(format!("{language}.mo"));
        // Little-endian whatever this machine is, as catalog.rs reads it.
        let done = Command::new("msgfmt")
            .args(["--check", "--endianness=little", "-o"])
            .arg(&mo)
            .arg(po.join(format!("{language}.po")))
            .output()
            .expect("msgfmt, from gettext, must be installed");
        assert!(done.status.success(), "{language}.po: {}", String::from_utf8_lossy(&done.stderr));
        writeln!(table, "({language:?}, include_bytes!({:?})),", mo.display().to_string()).expect("a String");
    }
    fs::write(Path::new(&out).join("catalogs.rs"), table + "];\n").expect("writing catalogs.rs");
}

fn read(pot: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for block in pot.split("\n\n") {
        let mut e = Entry::default();
        for line in block.lines() {
            if let Some(about) = line.strip_prefix("#. ") {
                e.about.push(about.to_owned());
            } else if let Some(text) = line.strip_prefix("msgctxt ") {
                e.name = unquote(text);
            } else if let Some(text) = line.strip_prefix("msgid ") {
                e.english = unquote(text);
            } else if let Some(text) = line.strip_prefix("msgid_plural ") {
                e.plural = Some(unquote(text));
            } else if line.starts_with('"') && !e.name.is_empty() {
                panic!("po/seidr.pot: wrapped text in {}: make it with tools/i18n/i18n.py", e.name);
            }
        }
        if !e.name.is_empty() {
            entries.push(e);
        }
    }
    entries
}

fn unquote(text: &str) -> String {
    let inner = text.trim().strip_prefix('"').and_then(|t| t.strip_suffix('"')).expect("quoted text in po/seidr.pot");
    let (mut out, mut chars) = (String::new(), inner.chars());
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some(c) => c,
                None => panic!("po/seidr.pot: a stray backslash: {text}"),
            },
            c => c,
        });
    }
    out
}

/// The names in `{braces}`, each once, in the order they come.
fn slots(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for part in text.split('{').skip(1) {
        let name = part.split('}').next().unwrap_or_default().to_owned();
        assert!(
            !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "bad placeholder: {text}"
        );
        if !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

fn messages(entries: &[Entry]) -> String {
    let mut rs = String::new();
    let mut all = String::new();
    for Entry { name, english, plural, about } in entries {
        let said = plural.as_deref().unwrap_or(english);
        writeln!(all, "({name:?}, {english:?}, {plural:?}),").expect("a String");
        writeln!(rs, "#[doc = {:?}]", format!("\u{201c}{said}\u{201d}")).expect("a String");
        for line in about {
            writeln!(rs, "#[doc = \"\"]\n#[doc = {line:?}]").expect("a String");
        }
        // How a number is written: "Format: size=.1 count=,".
        let formats: Vec<(&str, &str)> = about
            .iter()
            .filter_map(|l| l.strip_prefix("Format: "))
            .flat_map(str::split_whitespace)
            .map(|f| f.split_once('=').expect("Format: name=how"))
            .collect();
        let mut names = slots(&format!("{english}{said}"));
        if plural.is_some() && !names.iter().any(|n| n == "count") {
            names.push("count".to_owned());
        }
        if names.is_empty() {
            writeln!(rs, "pub const {name}: Msg = Msg::new({name:?}, {english:?});").expect("a String");
            continue;
        }
        let (mut kinds, mut fields, mut bounds, mut fill) = (vec![], String::new(), vec![], String::new());
        for (i, slot) in names.iter().enumerate() {
            let how = formats.iter().find(|(n, _)| n == slot).map(|(_, how)| *how);
            let (ty, bound, value) = match (plural.is_some() && slot == "count", how) {
                (true, None) => (format!("T{i}"), "Count", format!("self.{slot}.count()")),
                (true, Some(",")) => (format!("T{i}"), "Count", format!("number(self.{slot}.count())")),
                (false, Some(places)) if places.starts_with('.') => {
                    ("f64".to_owned(), "", format!("decimal(self.{slot}, {})", &places[1..]))
                }
                (false, None) => (format!("T{i}"), "std::fmt::Display", format!("self.{slot}")),
                (_, Some(how)) => panic!("{name}: don't know the format {slot}={how}"),
            };
            if !bound.is_empty() {
                bounds.push(format!("{ty}: {bound}"));
                kinds.push(ty.clone());
            }
            write!(fields, "pub {slot}: {ty}, ").expect("a String");
            write!(fill, "({slot:?}, &{value}), ").expect("a String");
        }
        let (kinds, bounds) = (kinds.join(", "), bounds.join(", "));
        let found = match plural {
            Some(plural) => format!("crate::plural({name:?}, {english:?}, {plural:?}, self.count.count())"),
            None => format!("crate::plain({name:?}, {english:?})"),
        };
        writeln!(
            rs,
            "pub struct {name}<{kinds}> {{ {fields} }}\n\
             impl<{bounds}> {name}<{kinds}> {{ pub fn text(&self) -> String {{ fill({found}, &[{fill}]) }} }}"
        )
        .expect("a String");
    }
    format!("{rs}\npub(crate) static ALL: &[(&str, &str, Option<&str>)] = &[\n{all}];\n")
}
