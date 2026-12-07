//! Answer text → lines → pages (specs/ui.md UI-3..5). Pure; width is measured by a closure so
//! tests don't need a font.

/// UI-4: light markdown cleanup so model output reads well as plain text.
pub fn clean_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        let mut l = trimmed;
        if l.starts_with("```") {
            continue; // drop code fence lines, keep their contents
        }
        while let Some(rest) = l.strip_prefix('#') {
            l = rest;
        }
        if l.len() != trimmed.len() {
            l = l.trim_start();
        }
        let bullet = ["- ", "* ", "+ "].iter().find_map(|b| l.strip_prefix(b));
        if let Some(rest) = bullet {
            out.push_str(indent);
            out.push_str("• ");
            l = rest;
        } else {
            out.push_str(indent);
        }
        out.push_str(&l.replace("**", "").replace("__", "").replace('`', ""));
    }
    out
}

/// UI-3: greedy word wrap. Paragraph breaks kept; empty lines kept; words wider than a line
/// are broken by character.
pub fn wrap(text: &str, max_width: f32, width: &dyn Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ').filter(|w| !w.is_empty()) {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if width(&candidate) <= max_width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            if width(word) <= max_width {
                line = word.to_string();
            } else {
                // Hard-break a long word.
                for ch in word.chars() {
                    let mut next = line.clone();
                    next.push(ch);
                    if width(&next) > max_width && !line.is_empty() {
                        lines.push(std::mem::take(&mut line));
                        line.push(ch);
                    } else {
                        line = next;
                    }
                }
            }
        }
        lines.push(line);
    }
    // Drop trailing empty lines (a stream often ends with "\n").
    while lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

/// UI-5: split lines into pages of `per_page` lines. Always at least one (possibly empty) page.
pub fn paginate(lines: &[String], per_page: usize) -> Vec<Vec<String>> {
    let per_page = per_page.max(1);
    if lines.is_empty() {
        return vec![Vec::new()];
    }
    lines.chunks(per_page).map(|c| c.to_vec()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixed-width stub: every char is 1 unit.
    fn w(s: &str) -> f32 {
        s.chars().count() as f32
    }

    #[test]
    fn ui3_greedy_wrap() {
        let lines = wrap("the quick brown fox jumps", 10.0, &w);
        assert_eq!(lines, vec!["the quick", "brown fox", "jumps"]);
        assert!(lines.iter().all(|l| w(l) <= 10.0));
    }

    #[test]
    fn ui3_paragraphs_and_blank_lines_kept() {
        let lines = wrap("one\n\ntwo three", 20.0, &w);
        assert_eq!(lines, vec!["one", "", "two three"]);
    }

    #[test]
    fn ui3_long_word_is_hard_broken() {
        let lines = wrap("ab abcdefghijkl cd", 5.0, &w);
        assert_eq!(lines, vec!["ab", "abcde", "fghij", "kl cd"]);
        assert!(lines.iter().all(|l| w(l) <= 5.0));
    }

    #[test]
    fn ui3_multibyte_safe() {
        let lines = wrap("naïve—résumé ünïcödé", 6.0, &w);
        assert!(lines.iter().all(|l| w(l) <= 6.0), "{lines:?}");
        assert_eq!(lines.concat().replace(' ', ""), "naïve—résuméünïcödé");
    }

    #[test]
    fn ui3_trailing_newlines_dropped_and_empty_text_is_one_line() {
        assert_eq!(wrap("hi\n\n", 10.0, &w), vec!["hi"]);
        assert_eq!(wrap("", 10.0, &w), vec![""]);
    }

    #[test]
    fn ui4_markdown_cleanup() {
        let s = "## Title\n- **bold** item\n* `code` item\n```python\nx = 1\n```\n  - nested";
        assert_eq!(clean_markdown(s), "Title\n• bold item\n• code item\n\nx = 1\n\n  • nested");
    }

    #[test]
    fn ui5_pages() {
        let lines: Vec<String> = (0..7).map(|i| i.to_string()).collect();
        let pages = paginate(&lines, 3);
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[2], vec!["6"]);
        assert_eq!(paginate(&[], 3), vec![Vec::<String>::new()]);
    }
}
