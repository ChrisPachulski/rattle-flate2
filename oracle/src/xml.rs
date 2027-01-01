//! Markup, as text that compresses well.

use crate::Rng;

const WORDS: [&str; 20] = [
    "a", "short", "walk", "by", "the", "river", "caf\u{E9}", "\u{6771}\u{4EAC}", "No. 12", "salt &amp; pepper", "&lt;new&gt;",
    "&#233;", "it&apos;s", "5 > 4", "a;b", "50%", "\u{1F600}", "l'\u{E9}t\u{E9}", "--", "?",
];

fn words(rng: &mut Rng, most: usize, out: &mut String) {
    for i in 0..rng.below(most + 1) {
        if i > 0 {
            out.push_str(rng.pick(&[" ", " ", " ", "\n", "  ", "\t"]));
        }
        out.push_str(rng.pick(&WORDS));
    }
}

/// A list with this many entries, each of about 200 bytes.
pub fn catalogue(rng: &mut Rng, entries: usize) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<catalogue>\n");
    for _ in 0..entries {
        let (month, day, group) = (1 + rng.below(12), 1 + rng.below(28), rng.below(40));
        out.push_str(&format!("  <entry added=\"2026-{month:02}-{day:02}\" group=\"g{group}\">\n    <title lang=\"en\">"));
        words(rng, 5, &mut out);
        out.push_str("</title>\n");
        if rng.one_in(2) {
            out.push_str("    <about>");
            words(rng, 20, &mut out);
            out.push_str("</about>\n");
        }
        out.push_str("  </entry>\n");
    }
    out.push_str("</catalogue>\n");
    out
}
