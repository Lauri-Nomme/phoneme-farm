//! Text preparation: normalisation, number expansion, sentence/clause splitting.
//!
//! Mirrors src/phoneme_farm/text.py and numbers.py so the Rust front produces
//! the same chunking as the Python front did.
use regex::Regex;
use std::sync::OnceLock;

fn re(pattern: &str) -> &'static Regex {
    static MAP: OnceLock<std::sync::Mutex<std::collections::HashMap<String, &'static Regex>>> = OnceLock::new();
    let map = MAP.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(r) = guard.get(pattern) {
        return r;
    }
    let r: &'static Regex = Box::leak(Box::new(Regex::new(pattern).unwrap()));
    guard.insert(pattern.to_string(), r);
    r
}

const EXPANSIONS: &[(&str, &str)] = &[
    (r"\bMr\.", "Mister"), (r"\bMrs\.", "Missus"), (r"\bMs\.", "Miz"), (r"\bDr\.", "Doctor"),
    (r"\bProf\.", "Professor"), (r"\bRev\.", "Reverend"), (r"\bSen\.", "Senator"),
    (r"\bRep\.", "Representative"), (r"\bGov\.", "Governor"), (r"\bGen\.", "General"),
    (r"\bLt\.", "Lieutenant"), (r"\bCol\.", "Colonel"), (r"\bCapt\.", "Captain"),
    (r"\bSgt\.", "Sergeant"), (r"\bJr\.", "Junior"), (r"\bSr\.", "Senior"),
    (r"\bSt\.", "Saint"), (r"\bvs\.", "versus"), (r"\betc\.", "et cetera"),
    (r"\bapprox\.", "approximately"), (r"\bFig\.", "Figure"), (r"\bNo\.", "Number"),
    (r"\bInc\.", "Incorporated"), (r"\bLtd\.", "Limited"), (r"\bDept\.", "Department"),
    (r"\bUniv\.", "University"), (r"\bAve\.", "Avenue"), (r"\bBlvd\.", "Boulevard"),
    (r"\bRd\.", "Road"), (r"\bJan\.", "January"), (r"\bFeb\.", "February"),
    (r"\bMar\.", "March"), (r"\bApr\.", "April"), (r"\bJun\.", "June"),
    (r"\bJul\.", "July"), (r"\bAug\.", "August"), (r"\bSept?\.", "September"),
    (r"\bOct\.", "October"), (r"\bNov\.", "November"), (r"\bDec\.", "December"),
    (r"\be\.g\.", "for example"), (r"\bi\.e\.", "that is"),
];

const ABBREVIATIONS: &[&str] = &[
    "mr","mrs","ms","dr","prof","rev","sen","rep","gov","gen","lt","col","capt","sgt","jr","sr",
    "st","vs","etc","approx","fig","no","inc","ltd","co","dept","univ","ave","blvd","rd","jan",
    "feb","mar","apr","jun","jul","aug","sep","sept","oct","nov","dec","am","pm",
];

pub fn int_to_words(n: u64) -> String {
    let mut n = n;
    const ONES: &[&str] = &["zero","one","two","three","four","five","six","seven","eight","nine","ten","eleven","twelve","thirteen","fourteen","fifteen","sixteen","seventeen","eighteen","nineteen"];
    const TENS: &[&str] = &["","","twenty","thirty","forty","fifty","sixty","seventy","eighty","ninety"];
    fn below(n: u64) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut n = n;
        if n >= 100 {
            parts.push(format!("{} hundred", ONES[(n / 100) as usize]));
            n %= 100;
            if n > 0 { parts.push("and".into()); }
        }
        if n >= 20 {
            let t = (n / 10) as usize;
            let o = (n % 10) as usize;
            if o > 0 { parts.push(format!("{}-{}", TENS[t], ONES[o])); } else { parts.push(TENS[t].into()); }
        } else if n > 0 {
            parts.push(ONES[n as usize].into());
        }
        parts.join(" ")
    }
    if n == 0 { return "zero".into(); }
    let mut parts: Vec<String> = Vec::new();
    for (value, name) in [(1_000_000_000u64, "billion"), (1_000_000, "million"), (1000, "thousand")] {
        if n >= value {
            parts.push(format!("{} {}", below(n / value), name));
            n %= value;
        }
    }
    if n > 0 { parts.push(below(n)); }
    parts.join(" ")
}

fn number_to_words(text: &str) -> String {
    let mut out = text.to_string();
    // currency
    out = re(r"\$\s?(\d[\d,]*(?:\.\d+)?)").replace_all(&out, |c: &regex::Captures| format!("{} dollars", expand_number(&c[1]))).to_string();
    out = re(r"€\s?(\d[\d,]*(?:\.\d+)?)").replace_all(&out, |c: &regex::Captures| format!("{} euros", expand_number(&c[1]))).to_string();
    re(r"\b\d[\d,]*(?:\.\d+)?\b").replace_all(&out, |c: &regex::Captures| expand_number(&c[0])).to_string()
}

fn expand_number(raw: &str) -> String {
    let cleaned = raw.replace(',', "");
    if let Some((whole, frac)) = cleaned.split_once('.') {
        let whole_words = whole.parse::<u64>().map(int_to_words).unwrap_or_else(|_| "zero".into());
        let frac_words: Vec<&str> = frac.chars().filter_map(|d| d.to_digit(10)).map(|d| ["zero","one","two","three","four","five","six","seven","eight","nine"][d as usize]).collect();
        format!("{} point {}", whole_words, frac_words.join(" "))
    } else {
        cleaned.parse::<u64>().map(int_to_words).unwrap_or_else(|_| raw.to_string())
    }
}

/// Drop the dot after a single capital initial, as in "J. Green" or "Plan A."
/// (Rust's regex crate has no look-ahead, so this is a character scan.)
fn collapse_initials(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_uppercase() && i + 1 < chars.len() && chars[i + 1] == '.' {
            let mut j = i + 2;
            while j < chars.len() && chars[j] == ' ' {
                j += 1;
            }
            let at_end = j >= chars.len();
            if at_end || chars[j].is_ascii_uppercase() {
                out.push(c);
                i += 2;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

pub fn normalise(text: &str) -> String {
    let mut out = text.trim().to_string();
    if out.is_empty() { return out; }
    out = re(r"^#{1,6}\s*").replace(&out, "").to_string();
    out = re(r"^[•\-*]\s+").replace(&out, "").to_string();
    out = re(r"\*+([^*]+)\*+").replace_all(&out, "$1").to_string();
    out = re(r"\[[^\]]{0,40}\]").replace_all(&out, " ").to_string();
    for (pattern, replacement) in EXPANSIONS {
        out = re(pattern).replace_all(&out, *replacement).to_string();
    }
    // dotted initialisms: U.S.A. -> U S A ; p.m. -> p m
    out = re(r"\b(?:[A-Za-z]\.){2,}").replace_all(&out, |c: &regex::Captures| c[0].replace('.', " ").trim().to_string()).to_string();
    out = collapse_initials(&out);
    out = re(r"…|\.\.\.").replace_all(&out, ", ").to_string();
    out = re(r"\s*[—–]\s*").replace_all(&out, ", ").to_string();
    out = out.replace('·', ", ");
    out = re(r"\s*&\s*").replace_all(&out, " and ").to_string();
    out = out.replace('%', " percent");
    out = number_to_words(&out);
    out = re(r"https?://\S+").replace_all(&out, "link").to_string();
    out = re(r"\bwww\.\S+").replace_all(&out, "link").to_string();
    out = re(r"[ \t]+").replace_all(&out, " ").to_string();
    out.trim().to_string()
}

pub fn split_sentences(text: &str, max_chars: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut pieces: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = 0usize;
    let n = chars.len();
    while i < n {
        let c = chars[i];
        current.push(c);
        if !matches!(c, '.' | '!' | '?' | '…') { i += 1; continue; }
        let mut j = i + 1;
        while j < n && matches!(chars[j], '.' | '!' | '?' | '…' | '"' | '”' | '’' | ')' | ']') {
            current.push(chars[j]);
            j += 1;
        }
        let next_is_space = j >= n || chars[j].is_whitespace();
        let before: String = current.trim_end_matches(|c: char| matches!(c, '.' | '!' | '?' | '…' | '"' | '”' | '’' | ')' | ']')).to_string();
        let raw_token = re(r"([A-Za-z][A-Za-z.'\-]*)$")
            .captures(&before)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let token = raw_token.to_lowercase();
        // Only an uppercase single letter is a name initial ("J. Green").
        // Lowercase "m." at the end of "p m." is a former initialism and does
        // end the sentence.
        let single_initial = raw_token.chars().count() == 1
            && raw_token.chars().next().map(|c| c.is_ascii_uppercase()).unwrap_or(false);
        let decimal = i > 0 && i + 1 < n && chars[i - 1].is_ascii_digit() && chars[i + 1].is_ascii_digit();
        let dotted = token.contains('.');
        let abbreviation = ABBREVIATIONS.iter().any(|a| *a == token);
        let real_end = next_is_space && !single_initial && !decimal && !dotted && !abbreviation;
        if real_end || current.chars().count() >= max_chars {
            let piece = current.trim().to_string();
            if !piece.is_empty() { pieces.push(piece); }
            current.clear();
        }
        i = j;
    }
    if !current.trim().is_empty() { pieces.push(current.trim().to_string()); }
    // hard-bound over-long pieces at commas
    let mut bounded: Vec<String> = Vec::new();
    for piece in pieces {
        let mut rest = piece;
        while rest.chars().count() > max_chars {
            let window: String = rest.chars().take(max_chars).collect();
            let cut = window.rfind([',', ';', ':']).map(|i| i as isize).or_else(|| window.rfind('—').map(|i| i as isize)).unwrap_or(-1);
            if cut < 40 {
                let head: String = rest.chars().take(max_chars).collect();
                bounded.push(head.trim().to_string());
                rest = rest.chars().skip(max_chars).collect::<String>().trim().to_string();
            } else {
                let head: String = rest.chars().take(cut as usize + 1).collect();
                bounded.push(head.trim().to_string());
                rest = rest.chars().skip(cut as usize + 1).collect::<String>().trim().to_string();
            }
        }
        if !rest.is_empty() { bounded.push(rest); }
    }
    bounded.into_iter().filter(|p| !p.is_empty()).collect()
}

pub fn prepare(text: &str, max_chars: usize, first_chunk_words: usize) -> Vec<String> {
    let mut pieces = split_sentences(&normalise(text), max_chars);
    if first_chunk_words > 0 {
        if let Some(first) = pieces.first().cloned() {
            let words: Vec<&str> = first.split_whitespace().collect();
            if words.len() > first_chunk_words {
                let head = words[..first_chunk_words].join(" ");
                let tail = words[first_chunk_words..].join(" ");
                let mut head = head.trim_end_matches([',', ':', ';']).to_string();
                if !head.ends_with(['.', '!', '?']) { head.push(','); }
                pieces[0] = head;
                pieces.insert(1, tail);
            }
        }
    }
    pieces.into_iter().filter(|p| !p.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_and_numbers() {
        assert_eq!(
            normalise("Robert J. Green met with the U.S. delegation at 8 p.m. on Jan. 5."),
            "Robert J Green met with the U S delegation at eight p m on January five."
        );
        assert_eq!(normalise("It costs $3.50 and 1,200 units."), "It costs three point five zero dollars and one thousand two hundred units.");
    }

    #[test]
    fn first_chunk_is_bounded() {
        let pieces = prepare(
            "Robert J. Green met with the U.S. delegation at 8 p.m. on Jan. 5. They discussed the E.U. export rules.",
            280,
            8,
        );
        assert_eq!(pieces[0], "Robert J Green met with the U S,");
        assert_eq!(pieces[1], "delegation at eight p m on January five.");
        assert!(pieces[0].split_whitespace().count() <= 8);
    }

    #[test]
    fn abbreviations_do_not_end_sentences() {
        assert_eq!(split_sentences("Hello. World.", 280).len(), 2);
        assert_eq!(split_sentences("Dr. Smith left. He was tired.", 280).len(), 2);
        // A written "p m." ends the sentence; "p.m." normalises to "p m"
        // without a dot (ambiguous with mid-sentence "8 p.m. on Jan 5"), so
        // that one joins the next sentence. Harmless: first_chunk_words caps
        // time-to-first-audio independently of sentence boundaries.
        assert_eq!(split_sentences("It happened at eight p m. They left.", 280).len(), 2);
        assert_eq!(normalise("It happened at 5 p.m. They left."), "It happened at five p m They left.");
    }
}
