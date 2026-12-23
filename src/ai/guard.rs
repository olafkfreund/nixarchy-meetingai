//! Interviewer mode must report evidence, never a verdict: reject model output that scores,
//! ranks or recommends, and retry once with a reminder.

use std::future::Future;

/// Error shown when the retry also contained an assessment.
pub const WITHHELD: &str = "The answer contained an assessment and was withheld.";

/// Appended to the prompt for the one retry.
pub const REMINDER: &str = "Your previous answer contained an assessment of the candidate. Report only what was said and what is unverified: no score, rating, ranking, hiring recommendation, or inference about emotion, personality, confidence or honesty.";

/// Whole words and phrases (compared case-insensitively on word boundaries).
const PATTERNS: &[&str] = &[
    "score",
    "scores",
    "rating",
    "ratings",
    "rank",
    "ranking",
    "hire",
    "no hire",
    "recommend hiring",
    "recommend against",
    "strong candidate",
    "weak candidate",
    "red flag",
    "culture fit",
    "good fit",
    "fit for",
    "nervous",
    "anxious",
    "confident",
    "confidence",
    "honest",
    "dishonest",
    "trustworthy",
    "personality",
    "seemed anxious",
    "seemed unsure",
];

/// The pattern that makes `text` an assessment, if any. False positives ("hire date")
/// only cost one retry, so the list stays strict. A quote that appears in the candidate's own
/// lines (`said`, any case or spacing) is their words, not the model's judgement, so it is
/// ignored; any other quote is checked like the rest. With no lines, everything is checked.
pub fn assessment(text: &str, said: &[String]) -> Option<&'static str> {
    let said: Vec<String> = said.iter().map(|l| squash(l)).collect();
    let text = unquoted(text, &said);
    if has_ratio(&text) {
        return Some("n/m");
    }
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let padded = format!(" {} ", words.join(" "));
    PATTERNS
        .iter()
        .find(|p| padded.contains(&format!(" {p} ")))
        .copied()
}

/// Lowercase with whitespace runs as one space.
fn squash(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text` without a "…", “…” or '…' span that `said` contains. An apostrophe inside a word is
/// not a quote, and a quote that never closes is kept (it must not hide what follows it).
fn unquoted(text: &str, said: &[String]) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '"' => Some('"'),
            '“' => Some('”'),
            '\'' if i == 0 || !chars[i - 1].is_alphanumeric() => Some('\''),
            _ => None,
        };
        let end = close.and_then(|q| {
            (i + 1..chars.len()).find(|&j| {
                chars[j] == q
                    && (q != '\'' || !chars.get(j + 1).is_some_and(|c| c.is_alphanumeric()))
            })
        });
        let spoken = end.filter(|&j| {
            let quote = squash(&chars[i + 1..j].iter().collect::<String>());
            said.iter().any(|l| l.contains(&quote))
        });
        match spoken {
            Some(j) => {
                out.push(' ');
                i = j + 1;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// "7/10", "8.5 / 10", "3 out of 5": two plain numbers, the first no larger than the second.
/// Not "24/7", "12/03" or "10.0.0.0/8".
fn has_ratio(text: &str) -> bool {
    let t = text.to_lowercase();
    ["/", "out of"].into_iter().any(|sep| {
        t.match_indices(sep).any(|(i, _)| {
            let before = t[..i].trim_end();
            let left = &before[before
                .trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
                .len()..];
            let after = t[i + sep.len()..].trim_start();
            let rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
            let right = &after[..after.len() - rest.len()];
            // Not part of a longer word or number: "1/10GbE", "1/10.5", "eth1/10".
            let whole = !before[..before.len() - left.len()].ends_with(char::is_alphanumeric)
                && !rest.starts_with(char::is_alphanumeric)
                && !rest
                    .strip_prefix('.')
                    .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
            whole
                && left.ends_with(|c: char| c.is_ascii_digit())
                && !right.starts_with('0')
                && matches!((left.parse::<f64>(), right.parse::<f64>()), (Ok(a), Ok(b)) if a <= b)
        })
    })
}

/// Run `call` (given extra prompt text, empty on the first try); on an assessment run it
/// once more with [`REMINDER`], and withhold the answer if that one also fails.
pub async fn with_retry<F, Fut>(said: &[String], mut call: F) -> Result<String, String>
where
    F: FnMut(&'static str) -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    for extra in ["", REMINDER] {
        let text = call(extra).await?;
        if assessment(&text, said).is_none() {
            return Ok(text);
        }
    }
    Err(WITHHELD.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ratio_is_a_score_only_when_it_can_be_one() {
        for score in [
            "7/10",
            "8.5/10",
            "3 out of 5",
            "rated 8 / 10.",
            "10/10",
            "0/5",
        ] {
            assert!(has_ratio(score), "{score}");
        }
        for other in [
            "24/7",
            "12/03",
            "10.0.0.0/8",
            "2026/12",
            "and/or",
            "10 out of 9",
            "ran out of 5",
            "1/10GbE",
            "1/10.5",
            "eth1/10",
            "/10",
        ] {
            assert!(!has_ratio(other), "{other}");
        }
    }

    #[test]
    fn flags_verdicts_and_passes_plain_probes() {
        for hit in [
            "7/10",
            "She gets 8 / 10 overall",
            "I'd hire her.",
            "They seemed nervous.",
            "A Strong Candidate",
            "Recommend against.",
            "Clear red flag here",
            "4 out of 5 on rust",
            "She lacks confidence",
            "Seemed anxious about it",
            "A good fit for the team",
            "Not trustworthy",
            "He said \"fine\" but she is a strong candidate",
            "It's a 'maybe' and I'd hire her",
            "An unclosed \"quote then I'd hire her",
            "My assessment: \"hire her\"",
        ] {
            assert!(assessment(hit, &[]).is_some(), "{hit}");
        }
        let said = [
            "So I got a 9/10   rating in the story".to_owned(),
            "I was nervous and 7/10 confident".to_owned(),
            "I was anxious that day, to be honest".to_owned(),
        ];
        for miss in [
            "What was your part in the migration?",
            "Tell me about the failure rate.",
            "She said \"I got a 9/10 RATING\" in the story, so ask about that",
            "She said \u{201c}I was nervous and 7/10 confident\u{201d}, which part?",
            "Quoted: 'I was anxious that day' - what changed?",
            "She said \"to be honest\" - about what?",
            "Don't assume; it's the candidate's call",
        ] {
            assert!(assessment(miss, &said).is_none(), "{miss}");
        }
        // A quote the candidate never said is the model's own words.
        assert!(assessment("My assessment: \"hire her\"", &said).is_some());
        assert!(assessment("She said \"to be honest\"", &[]).is_some());
        assert_eq!(assessment("Their hire date", &[]), Some("hire"));
    }

    #[tokio::test]
    async fn retries_once_then_withholds() {
        let mut calls = Vec::new();
        let ok = with_retry(&[], |extra| {
            calls.push(extra);
            let reply = if extra.is_empty() {
                "She is a strong candidate"
            } else {
                "Ask about the migration"
            };
            async move { Ok(reply.to_owned()) }
        })
        .await;
        assert_eq!(ok.unwrap(), "Ask about the migration");
        assert_eq!(calls, ["", REMINDER]);

        let n = std::cell::Cell::new(0);
        let err = with_retry(&[], |_| {
            n.set(n.get() + 1);
            async { Ok("7/10".to_owned()) }
        })
        .await;
        assert_eq!((err.unwrap_err().as_str(), n.get()), (WITHHELD, 2));
    }
}
