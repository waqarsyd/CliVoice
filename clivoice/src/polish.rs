//! Tidying up what the user said, the way they would have written it: without
//! hesitations, words said twice, and full stops in the middle of a sentence.
//!
//! This only leaves out what carries no meaning. It must never guess which
//! instruction a correction such as "no, on Tuesday" replaces: the agent
//! understands that from the conversation.

/// Sounds that people make while they think.
const HESITATIONS: [&str; 14] = [
    "um",
    "umm",
    "uhm",
    "uh",
    "uhh",
    "uhm",
    "erm",
    "er",
    "ah",
    "ahh",
    "hmm",
    "mmm",
    "उम्म",
    "हम्म",
];

/// Words that hold a sentence together. Said twice in a row they are a slip,
/// where "very very" or "five, five" may be meant. A sentence rarely ends with
/// one, either.
const SMALL: &[&str] = &[
    "a",
    "an",
    "the",
    "to",
    "of",
    "in",
    "on",
    "at",
    "by",
    "for",
    "from",
    "with",
    "into",
    "about",
    "and",
    "or",
    "but",
    "so",
    "because",
    "then",
    "than",
    "if",
    "when",
    "while",
    "where",
    "whether",
    "which",
    "who",
    "how",
    "what",
    "is",
    "are",
    "was",
    "were",
    "am",
    "be",
    "can",
    "could",
    "will",
    "would",
    "should",
    "do",
    "does",
    "i",
    "we",
    "you",
    "it",
    "they",
    "he",
    "she",
    "this",
    "these",
    "my",
    "your",
    "our",
    "their",
    "just",
    "also",
    "please",
    "और",
    "या",
    "तो",
    "कि",
    "को",
    "का",
    "की",
    "के",
    "में",
    "से",
    "पर",
    "मैं",
    "यह",
];

/// Small words that can also be the last one, as in "Turn it on".
const CAN_END: &[&str] = &[
    "am", "could", "would", "should", "will", "he", "she", "when", "on", "in", "by", "for", "from",
    "with", "about", "to", "of", "then", "how", "what", "who", "where", "is", "are", "was", "do",
    "does", "can", "it", "you", "this", "these", "they", "also", "please",
];

/// Changing any of these could change what the user asked for.
const NEVER_TOUCH: [&str; 7] = ["no", "not", "never", "don't", "dont", "नहीं", "मत"];

/// Numbers may be said twice on purpose, as in "one to three, one to three".
const NUMBERS: [&str; 11] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
];

pub fn turn(text: String) -> String {
    if std::env::var("CLIVOICE_INPUT").as_deref() == Ok("verbatim") {
        return text;
    }
    clean(&text)
}

/// Whether the user has clearly not finished their sentence.
pub fn is_hanging(text: &str) -> bool {
    // Qwen can switch between Devanagari and Latin within a Hinglish turn.
    const HINGLISH_CONNECTORS: &[&str] = &[
        "लेकिन",
        "क्योंकि",
        "अगर",
        "ताकि",
        "फिर",
        "lekin",
        "kyunki",
        "agar",
        "taaki",
        "aur",
    ];
    let last = text.split_whitespace().next_back().map(plain);
    last.is_some_and(|word| {
        HINGLISH_CONNECTORS.contains(&word.as_str())
            || SMALL.contains(&word.as_str()) && !CAN_END.contains(&word.as_str())
    })
}

/// Whether this only shows that the user is following, as people do while
/// someone else talks. It is no reason to stop talking.
pub fn is_nod(text: &str) -> bool {
    const NODS: &[&str] = &[
        "ok",
        "okay",
        "yeah",
        "yes",
        "yep",
        "yup",
        "right",
        "sure",
        "alright",
        "cool",
        "nice",
        "great",
        "good",
        "i see",
        "got it",
        "haan",
        "achha",
        "accha",
        "ठीक है",
        "हाँ",
        "हां",
        "अच्छा",
    ];
    let words: Vec<_> = text.split_whitespace().map(plain).collect();
    let all = words.join(" ");
    let mut rest = all.as_str();
    while let Some(nod) = NODS.iter().find(|nod| {
        rest.strip_prefix(**nod)
            .is_some_and(|after| after.is_empty() || after.starts_with(' '))
    }) {
        rest = rest[nod.len()..].trim_start();
    }
    rest.is_empty() && (1..=4).contains(&words.len())
}

/// Put together what was heard between pauses. The speech model ends each piece
/// with a full stop, even where the user only stopped to think.
pub fn join<'a>(pieces: impl IntoIterator<Item = &'a str>) -> String {
    join_pieces(pieces.into_iter().map(|text| (text, false)))
}

/// A forced cut interrupted continuous speech. Its terminal full stop came
/// from the recognizer's segment boundary, even if the words looked complete.
pub fn join_pieces<'a>(pieces: impl IntoIterator<Item = (&'a str, bool)>) -> String {
    let verbatim = std::env::var("CLIVOICE_INPUT").as_deref() == Ok("verbatim");
    let mut whole = String::new();
    let mut forced_cut = false;
    for (piece, cut_after) in pieces {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        if whole.is_empty() {
            whole = piece.to_owned();
            forced_cut = cut_after;
            continue;
        }
        let ends_openly = is_hanging(&whole) || whole.ends_with("..") || whole.ends_with('…');
        if !verbatim && (forced_cut || ends_openly) && !whole.ends_with(['?', '!']) {
            whole.truncate(whole.trim_end_matches(['.', '…', '।', ' ']).len());
            whole.push(' ');
            let (first, rest) = piece.split_at(piece.find(' ').unwrap_or(piece.len()));
            // Leave names as they are.
            let plain_first = plain(first);
            let ordinary_words = [
                "button", "change", "close", "file", "folder", "open", "price", "run", "save",
                "test", "text", "window",
            ];
            if first != "I"
                && (SMALL.contains(&plain_first.as_str())
                    || ordinary_words.contains(&plain_first.as_str()))
            {
                whole.push_str(&first.to_lowercase());
            } else {
                whole.push_str(first);
            }
            whole.push_str(rest);
        } else {
            whole.push(' ');
            whole.push_str(piece);
        }
        forced_cut = cut_after;
    }
    whole
}

/// Lower case, without the punctuation around it.
fn plain(word: &str) -> String {
    word.trim_matches(|c: char| c.is_ascii_punctuation() || matches!(c, '…' | '।'))
        .to_lowercase()
}

fn ends_sentence(word: &str) -> bool {
    word.ends_with(['.', '!', '?', '।', '…'])
}

fn clean(text: &str) -> String {
    let mut sentences: Vec<Vec<&str>> = vec![Vec::new()];
    for word in text.split_whitespace() {
        sentences.last_mut().unwrap().push(word);
        if ends_sentence(word) {
            sentences.push(Vec::new());
        }
    }
    let cleaned: Vec<_> = sentences
        .into_iter()
        .map(|words| {
            if is_literal(&words) {
                words.join(" ")
            } else {
                sentence(words)
            }
        })
        .filter(|sentence| !sentence.is_empty())
        .collect();
    let cleaned = cleaned.join(" ");
    // Saying only "um" is still something: let the caller see it.
    if cleaned.is_empty() {
        text.to_owned()
    } else {
        cleaned
    }
}

/// Whether the user dictates something that has to stay exactly as it is.
fn is_literal(words: &[&str]) -> bool {
    words.iter().any(|word| {
        word.contains(['"', '`', '“', '”', '/', '\\', '=', '_', '{', '}'])
            || matches!(
                plain(word).as_str(),
                "verbatim"
                    | "literally"
                    | "exactly"
                    | "quote"
                    | "spell"
                    | "variable"
                    | "named"
                    | "called"
                    | "regex"
                    | "password"
                    | "repeat"
                    | "commit"
            )
    })
}

fn sentence(words: Vec<&str>) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut was_dropped_first = false;
    for (n, word) in words.iter().enumerate() {
        let is_pause = HESITATIONS.contains(&plain(word).as_str())
            // "you know," between commas or at the start.
            || plain(word) == "you" && is_you_know(&words, n)
            || n > 0 && plain(word) == "know" && is_you_know(&words, n - 1);
        if !is_pause {
            kept.push((*word).to_owned());
            continue;
        }
        was_dropped_first |= kept.is_empty();
        if plain(word) == "know"
            && let Some(last) = kept.last_mut()
        {
            last.truncate(last.trim_end_matches(',').len());
        }
        // Keep the end of the sentence, as in "Is it ready, uh?"
        if let Some(last) = kept.last_mut()
            && ends_sentence(word)
        {
            let end = last.trim_end_matches(',').len();
            last.truncate(end);
            last.push_str(&word[word.trim_end_matches(['.', '!', '?', '।', '…']).len()..]);
        }
    }
    // A slip can follow another, as in "to to to", so look again each time.
    let mut start = 0;
    while start < kept.len() {
        match (1..=5).rev().find(|&length| is_slip(&kept, start, length)) {
            Some(length) => {
                // The second time is the one that the user went on from.
                let first = kept[start].clone();
                kept.drain(start..start + length);
                if first.starts_with(char::is_uppercase) {
                    kept[start] = capitalized(&kept[start]);
                }
                start = start.saturating_sub(5);
            }
            None => start += 1,
        }
    }
    if was_dropped_first && let Some(first) = kept.first_mut() {
        *first = capitalized(first);
    }
    kept.join(" ")
}

fn is_you_know(words: &[&str], n: usize) -> bool {
    plain(words[n]) == "you"
        && !words[n].ends_with(',')
        && words.get(n + 1).is_some_and(|next| *next == "know,")
        && (n == 0 || words[n - 1].ends_with(','))
}

/// Whether the `length` words at `start` are said again right after.
fn is_slip(words: &[String], start: usize, length: usize) -> bool {
    let Some(both) = words.get(start..start + 2 * length) else {
        return false;
    };
    let (first, second) = both.split_at(length);
    let first: Vec<_> = first.iter().map(|word| plain(word)).collect();
    first
        .iter()
        .zip(second)
        .all(|(a, b)| !a.is_empty() && *a == plain(b))
        && first.iter().any(|word| SMALL.contains(&word.as_str()))
        && !first.iter().any(|word| {
            NEVER_TOUCH.contains(&word.as_str())
                || NUMBERS.contains(&word.as_str())
                || word.contains(|c: char| c.is_numeric())
        })
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hesitations_and_slips_are_left_out() {
        for (said, meant) in [
            (
                "Um, if you, if you could hear me, uh, please respond.",
                "If you could hear me, please respond.",
            ),
            ("I, I need the file.", "I need the file."),
            ("Um, फ़ाइल खोलो।", "फ़ाइल खोलो।"),
            ("Open the the the file.", "Open the file."),
            (
                "Now the second work is on the on the window. Ah. Look there.",
                "Now the second work is on the window. Look there.",
            ),
            (
                "We don't have enough limit to to see our work.",
                "We don't have enough limit to see our work.",
            ),
            (
                "And in Claude, we are and in and in Codex, we are using a dollar sign.",
                "And in Claude, we are and in Codex, we are using a dollar sign.",
            ),
            ("It is, you know, too slow.", "It is too slow."),
            ("Is it ready, uh?", "Is it ready?"),
            ("मुझे को को फ़ाइल दिखाओ।", "मुझे को फ़ाइल दिखाओ।"),
        ] {
            assert_eq!(clean(said), meant);
        }
    }

    #[test]
    fn what_could_be_meant_is_kept() {
        for line in [
            "No, no, don't delete it.",
            "Change blue to red, actually green.",
            "Stop.",
            "Um.",
            "Repeat I, I twice.",
            "Say \"um, uh, okay\".",
            "git commit -m \"I, I\"",
            "Use C:\\Work\\um, please.",
            "Never, ever deploy.",
            "Use 5, 5, 5.",
            "Count one to three, one to three.",
            "It is very, very slow.",
            "Use different different voices.",
            "धीरे धीरे बोलो।",
            "Do you know the answer?",
            "Do not, do not push it.",
            "Send it on Monday, no, on Tuesday.",
        ] {
            assert_eq!(clean(line), line);
        }
    }

    #[test]
    fn nods_are_told_from_instructions() {
        for text in ["Okay.", "Yeah, right.", "I see.", "Got it.", "हाँ, ठीक है।"]
        {
            assert!(is_nod(text), "{text}");
        }
        for text in [
            "Stop.",
            "No.",
            "Wait.",
            "Okay, stop.",
            "I",
            "It.",
            "Yes, make it blue.",
        ] {
            assert!(!is_nod(text), "{text}");
        }
    }

    #[test]
    fn a_literal_sentence_does_not_stop_the_rest() {
        assert_eq!(
            clean("Open src/main.rs, um, now. Then, uh, run the the tests."),
            "Open src/main.rs, um, now. Then, run the tests."
        );
    }

    #[test]
    fn pieces_become_sentences_again() {
        assert_eq!(
            join(["We can switch the.", "Voice of the agent."]),
            "We can switch the Voice of the agent."
        );
        assert_eq!(
            join(["Rather than switching a.", "So we do.", "Yes."]),
            "Rather than switching a so we do. Yes."
        );
        assert_eq!(
            join(["Open it and", "I will look."]),
            "Open it and I will look."
        );
        assert_eq!(
            join(["Turn it on.", "Then stop."]),
            "Turn it on. Then stop."
        );
        assert_eq!(join(["", "Do this."]), "Do this.");
        assert_eq!(
            join_pieces([("Update the total.", true), ("Price at the top.", false)]),
            "Update the total price at the top."
        );
        assert_eq!(
            join_pieces([("Can you open it?", true), ("Codex needs this.", false)]),
            "Can you open it? Codex needs this."
        );
        assert_eq!(
            join(["Read the result and.", "Close the window."]),
            "Read the result and close the window."
        );
    }
}
