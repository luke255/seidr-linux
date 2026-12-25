//! Licence texts are broken into lines of about 70 letters. On a page, a paragraph is as wide as there's room for.

/// The same with a line for each paragraph, and an empty one between them.
pub fn flowing(text: &str) -> String {
    let mut paragraphs: Vec<String> = vec![];
    let mut open = false;
    for line in text.lines().map(str::trim) {
        match paragraphs.last_mut().filter(|_| open && !line.is_empty()) {
            Some(p) => {
                p.push(' ');
                p.push_str(line);
            }
            None if !line.is_empty() => paragraphs.push(line.to_owned()),
            None => {}
        }
        open = !line.is_empty();
    }
    paragraphs.join("\n\n")
}

#[cfg(test)]
mod tests {
    // SET-120
    #[test]
    fn a_line_for_each_paragraph() {
        let text = "\n   TITLE\n \n  One is\n  broken up. \n\n\nTwo\r\nas well\n";
        assert_eq!(super::flowing(text), "TITLE\n\nOne is broken up.\n\nTwo as well");
        assert_eq!(super::flowing(" \n\n"), "");
    }
}
