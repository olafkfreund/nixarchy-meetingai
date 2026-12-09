//! Measures sherpa-onnx hotwords for the Parakeet model (#136): greedy decoding (today),
//! `modified_beam_search` without hotwords, and with the name list as hotwords at two scores.
//! Prints one JSON line per configuration and a Markdown table.
//! Usage: hotwords_eval --audio DIR --names FILE [--model-dir DIR] [--show N]
//! DIR holds `<id>.wav` (16 kHz mono) with `<id>.txt` reference text (tools/hotwords/make_audio.sh).
//!
//! sherpa-onnx logs hotword encoding problems to stderr and still builds the recognizer, so a
//! run only counts when its stderr has no "Cannot find ID" or "failed to encode" line.

use nixarchy_meetingai::speech::stt::parakeet;
use serde_json::json;
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::path::{Path, PathBuf};
use std::time::Instant;

const RATE: usize = 16_000;
/// Seconds of audio per piece for the live-sized timing, as the daemon decodes.
const PIECE_SECONDS: usize = 30;

/// One configuration of the recognizer.
struct Setup {
    label: &'static str,
    method: &'static str,
    hotwords_score: Option<f32>,
}

const SETUPS: [Setup; 4] = [
    Setup {
        label: "greedy (today)",
        method: "greedy_search",
        hotwords_score: None,
    },
    Setup {
        label: "beam 4",
        method: "modified_beam_search",
        hotwords_score: None,
    },
    Setup {
        label: "beam 4 + hotwords 1.5",
        method: "modified_beam_search",
        hotwords_score: Some(1.5),
    },
    Setup {
        label: "beam 4 + hotwords 3.0",
        method: "modified_beam_search",
        hotwords_score: Some(3.0),
    },
];

fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric() || *c == '\'')
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Start positions of every non-overlapping occurrence of `needle` in `hay`.
fn occurrences(hay: &[String], needle: &[String]) -> Vec<usize> {
    let mut at = Vec::new();
    let mut i = 0;
    while !needle.is_empty() && i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()] == *needle {
            at.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    at
}

/// Word errors on the reference words that are not names, after a minimum-edit alignment of
/// the whole sentence: substitutions and deletions of non-name words, and insertions unless they
/// sit next to a name (a misheard name often splits into extra words).
fn other_errors(r: &[String], h: &[String], is_name: &[bool]) -> usize {
    let (n, m) = (r.len(), h.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    d[0] = (0..=m).collect();
    for i in 1..=n {
        for j in 1..=m {
            d[i][j] = (d[i - 1][j - 1] + usize::from(r[i - 1] != h[j - 1]))
                .min(d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1);
        }
    }
    let near_name = |i: usize| (i > 0 && is_name[i - 1]) || (i < n && is_name[i]);
    let (mut i, mut j, mut errors) = (n, m, 0);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && d[i][j] == d[i - 1][j - 1] + usize::from(r[i - 1] != h[j - 1]) {
            errors += usize::from(r[i - 1] != h[j - 1] && !is_name[i - 1]);
            i -= 1;
            j -= 1;
        } else if i > 0 && d[i][j] == d[i - 1][j] + 1 {
            errors += usize::from(!is_name[i - 1]);
            i -= 1;
        } else {
            errors += usize::from(!near_name(i));
            j -= 1;
        }
    }
    errors
}

#[derive(Debug, Default, PartialEq)]
struct Score {
    names_said: usize,
    names_hit: usize,
    false_names: usize,
    other_errors: usize,
    other_words: usize,
}

/// Name mentions said and heard (all of a name's words in order, every occurrence), extra
/// mentions heard, and word errors on the words that are not names.
fn score(reference: &str, hypothesis: &str, names: &[Vec<String>]) -> Score {
    let (r, h) = (words(reference), words(hypothesis));
    let mut s = Score::default();
    let mut is_name = vec![false; r.len()];
    for name in names {
        let said = occurrences(&r, name);
        let heard = occurrences(&h, name).len();
        s.names_said += said.len();
        s.names_hit += said.len().min(heard);
        s.false_names += heard.saturating_sub(said.len());
        for at in said {
            is_name[at..at + name.len()].fill(true);
        }
    }
    s.other_errors = other_errors(&r, &h, &is_name);
    s.other_words = is_name.iter().filter(|n| !**n).count();
    s
}

/// A `bpe.vocab` for sherpa-onnx's hotword encoder, made from the model's `tokens.txt`: every
/// piece at the same score, so encoding prefers the fewest, longest pieces. The shipped model
/// has no vocab of its own, and sherpa-onnx refuses phrase hotwords without one.
fn bpe_vocab(tokens: &str) -> String {
    tokens
        .lines()
        .filter_map(|l| l.rsplit_once(' ').map(|(t, _)| t))
        .filter(|t| !(t.starts_with('<') && t.ends_with('>')))
        .map(|t| format!("{t}\t-1\n"))
        .collect()
}

fn recognizer(
    model: &Path,
    setup: &Setup,
    hotwords: &Path,
    vocab: &Path,
) -> Option<OfflineRecognizer> {
    let path = |f: &str| Some(model.join(f).to_string_lossy().into_owned());
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.transducer = OfflineTransducerModelConfig {
        encoder: path("encoder.int8.onnx"),
        decoder: path("decoder.int8.onnx"),
        joiner: path("joiner.int8.onnx"),
    };
    config.model_config.tokens = path("tokens.txt");
    config.model_config.model_type = Some("nemo_transducer".into());
    config.model_config.num_threads = 4;
    config.decoding_method = Some(setup.method.into());
    config.max_active_paths = 4;
    if let Some(score) = setup.hotwords_score {
        config.hotwords_file = Some(hotwords.to_string_lossy().into_owned());
        config.hotwords_score = score;
        config.model_config.modeling_unit = Some("bpe".into());
        config.model_config.bpe_vocab = Some(vocab.to_string_lossy().into_owned());
    }
    OfflineRecognizer::create(&config)
}

fn decode(rec: &OfflineRecognizer, samples: &[f32]) -> String {
    let stream = rec.create_stream();
    stream.accept_waveform(RATE as i32, samples);
    rec.decode(&stream);
    stream.get_result().map(|r| r.text).unwrap_or_default()
}

fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    if spec.sample_rate != RATE as u32 || spec.channels != 1 || spec.bits_per_sample != 16 {
        return Err(format!("{}: want 16 kHz mono 16-bit", path.display()));
    }
    reader
        .samples::<i16>()
        .map(|s| s.map(|v| f32::from(v) / 32768.0).map_err(|e| e.to_string()))
        .collect()
}

/// Clips joined with 0.3 s of silence into pieces of at most 30 s, to time decoding at the
/// daemon's piece length.
fn live_pieces(clips: &[(Vec<f32>, String)]) -> Vec<Vec<f32>> {
    let gap = vec![0.0; RATE * 3 / 10];
    let mut pieces: Vec<Vec<f32>> = vec![Vec::new()];
    for (samples, _) in clips {
        let full = pieces.last().is_some_and(|p| {
            !p.is_empty() && p.len() + gap.len() + samples.len() > PIECE_SECONDS * RATE
        });
        if full {
            pieces.push(Vec::new());
        }
        let last = pieces.last_mut().expect("one piece at least");
        if !last.is_empty() {
            last.extend_from_slice(&gap);
        }
        last.extend_from_slice(samples);
    }
    pieces
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let audio = PathBuf::from(arg("--audio").ok_or("--audio DIR is required")?);
    let names_file = PathBuf::from(arg("--names").ok_or("--names FILE is required")?);
    let model = arg("--model-dir")
        .map(PathBuf::from)
        .or_else(parakeet::model_dir)
        .ok_or("no model directory")?;
    // --show N prints the first N transcripts per configuration, to check the scoring by eye.
    let show: usize = arg("--show").and_then(|n| n.parse().ok()).unwrap_or(0);
    let name_lines: Vec<String> = std::fs::read_to_string(&names_file)
        .map_err(|e| e.to_string())?
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let names: Vec<Vec<String>> = name_lines.iter().map(|n| words(n)).collect();
    // A fresh directory of our own: create_dir fails rather than reuse one that exists.
    let scratch = std::env::temp_dir().join(format!("hotwords-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&scratch).map_err(|e| e.to_string())?;
    let hotwords = scratch.join("hotwords.txt");
    std::fs::write(
        &hotwords,
        name_lines
            .iter()
            .map(|n| n.clone() + "\n")
            .collect::<String>(),
    )
    .map_err(|e| e.to_string())?;
    let vocab = scratch.join("bpe.vocab");
    let tokens = std::fs::read_to_string(model.join("tokens.txt")).map_err(|e| e.to_string())?;
    std::fs::write(&vocab, bpe_vocab(&tokens)).map_err(|e| e.to_string())?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&audio)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .collect();
    files.sort();
    let clips: Vec<(Vec<f32>, String)> = files
        .iter()
        .map(|w| {
            Ok((
                read_wav(w)?,
                std::fs::read_to_string(w.with_extension("txt")).map_err(|e| e.to_string())?,
            ))
        })
        .collect::<Result<_, String>>()?;
    if clips.is_empty() {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(format!("no .wav files in {}", audio.display()));
    }
    let pieces = live_pieces(&clips);
    println!(
        "| Configuration | Accepted | Name recall | False names | Other-word errors | Transcripts unlike beam 4 | RTF p95 (clips) | RTF median (30 s pieces) | RTF p95 (30 s pieces) |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    let mut beam: Option<Vec<String>> = None;
    for setup in &SETUPS {
        let Some(rec) = recognizer(&model, setup, &hotwords, &vocab) else {
            println!("{}", json!({"setup": setup.label, "accepted": false}));
            println!("| {} | no | | | | | | | |", setup.label);
            continue;
        };
        let mut total = Score::default();
        let mut rtfs = Vec::new();
        let mut texts = Vec::new();
        for (samples, reference) in &clips {
            let start = Instant::now();
            let text = decode(&rec, samples);
            rtfs.push(start.elapsed().as_secs_f64() / (samples.len() as f64 / RATE as f64));
            if texts.len() < show {
                eprintln!("{}: ref {:?} hyp {:?}", setup.label, reference.trim(), text);
            }
            let s = score(reference, &text, &names);
            total.names_said += s.names_said;
            total.names_hit += s.names_hit;
            total.false_names += s.false_names;
            total.other_errors += s.other_errors;
            total.other_words += s.other_words;
            texts.push(text);
        }
        let mut piece_rtfs: Vec<f64> = pieces
            .iter()
            .map(|p| {
                let start = Instant::now();
                decode(&rec, p);
                start.elapsed().as_secs_f64() / (p.len() as f64 / RATE as f64)
            })
            .collect();
        rtfs.sort_by(f64::total_cmp);
        piece_rtfs.sort_by(f64::total_cmp);
        let differ = beam
            .as_ref()
            .map(|b| b.iter().zip(&texts).filter(|(a, b)| a != b).count());
        if setup.label == "beam 4" {
            beam = Some(texts.clone());
        }
        let recall = total.names_hit as f64 / total.names_said.max(1) as f64;
        let wer = total.other_errors as f64 / total.other_words.max(1) as f64;
        let (p95, piece_median, piece_p95) = (
            percentile(&rtfs, 0.95),
            percentile(&piece_rtfs, 0.5),
            percentile(&piece_rtfs, 0.95),
        );
        println!(
            "{}",
            json!({"setup": setup.label, "accepted": true, "files": clips.len(), "pieces": pieces.len(),
                   "names_said": total.names_said, "names_hit": total.names_hit,
                   "false_names": total.false_names, "other_word_error_rate": wer,
                   "differ_from_beam": differ, "rtf_p95_clips": p95, "rtf_median_pieces": piece_median, "rtf_p95_pieces": piece_p95})
        );
        println!(
            "| {} | yes | {}/{} ({:.0}%) | {} | {:.1}% | {} | {:.3} | {:.3} | {:.3} |",
            setup.label,
            total.names_hit,
            total.names_said,
            recall * 100.0,
            total.false_names,
            wer * 100.0,
            differ.map_or("–".into(), |n| format!("{n}/{}", clips.len())),
            p95,
            piece_median,
            piece_p95
        );
    }
    let _ = std::fs::remove_dir_all(&scratch);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<Vec<String>> {
        ["Kirrane Ovashti", "Quorvex"]
            .iter()
            .map(|n| words(n))
            .collect()
    }

    #[test]
    fn an_exact_name_is_a_hit_and_other_words_score_zero_errors() {
        let s = score(
            "Ask Kirrane Ovashti about Quorvex.",
            "ask kirrane ovashti about quorvex",
            &names(),
        );
        assert_eq!(
            (
                s.names_said,
                s.names_hit,
                s.false_names,
                s.other_errors,
                s.other_words
            ),
            (2, 2, 0, 0, 2)
        );
    }

    #[test]
    fn a_partly_heard_name_is_a_miss() {
        let s = score("Ask Kirrane Ovashti.", "Ask Karan Ovashti.", &names());
        assert_eq!((s.names_said, s.names_hit), (1, 0));
    }

    #[test]
    fn every_mention_counts() {
        let s = score("Quorvex and Quorvex again", "Quorvex and again", &names());
        assert_eq!((s.names_said, s.names_hit, s.false_names), (2, 1, 0));
        let extra = score("Quorvex now", "Quorvex Quorvex now", &names());
        assert_eq!((extra.names_hit, extra.false_names), (1, 1));
    }

    #[test]
    fn a_name_heard_but_not_said_is_false() {
        let s = score("Ask the team.", "Ask Quorvex team.", &names());
        assert_eq!((s.names_said, s.false_names), (0, 1));
    }

    #[test]
    fn a_misheard_name_does_not_count_against_the_other_words() {
        let s = score(
            "Can Kirrane Ovashti send it",
            "Can Curan Ova Shti send it",
            &names(),
        );
        assert_eq!((s.names_hit, s.other_errors, s.other_words), (0, 0, 3));
    }

    #[test]
    fn other_word_errors_count_insertions_away_from_names() {
        let s = score("send the plan", "please send the plan", &names());
        assert_eq!((s.other_errors, s.other_words), (1, 3));
        let s = score(
            "Kirrane Ovashti will send the plan",
            "Kirrane Ovashti will sent plan",
            &names(),
        );
        assert_eq!((s.other_errors, s.other_words), (2, 4));
    }

    #[test]
    fn the_vocab_keeps_pieces_and_drops_special_tokens() {
        let v = bpe_vocab("<unk> 0\n▁K 430\nira 7\n<|en|> 9\n");
        assert_eq!(v, "▁K\t-1\nira\t-1\n");
    }

    #[test]
    fn clips_join_into_pieces_of_at_most_thirty_seconds() {
        let clip = (vec![0.0; RATE * 10], String::new());
        let pieces = live_pieces(&[clip.clone(), clip.clone(), clip.clone(), clip]);
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().all(|p| p.len() <= PIECE_SECONDS * RATE));
    }
}
