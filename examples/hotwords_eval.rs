//! Measures sherpa-onnx hotwords for the Parakeet model (#136, #168).
//!
//! Without a glossary: greedy decoding (today) and `modified_beam_search` with 1 and 4 paths.
//! With a glossary at score 1.5 (#168), at both widths, three lists shaped like a meeting's:
//! 5 spoken names; 10 spoken names and 10 distractors (invented, never said); all 20 spoken
//! names and 20 distractors. Recall counts only mentions of the spoken names on the list, and is
//! compared with greedy on the same mentions. Two more runs check the per-stream hotword string
//! against `hotwords_file` with the 20 names. The clips are also joined into 30 s pieces (about
//! 5 minutes in all) for the long-conversation errors and RTF.
//!
//! Usage: hotwords_eval --audio DIR --names FILE --distractors FILE [--model-dir DIR] [--show N]
//!        [--daemon-path]
//!
//! `--daemon-path` (#168 step 5) instead decodes every clip through the daemon's own
//! `parakeet::preload` and `parakeet::transcribe`: with hotwords on and the 20 names, then off.
//! It compares them with this example's own recogniser, beam 4 with the 20 names per stream and
//! greedy, in the same run. The model directory must be the daemon's
//! (`NIXARCHY_MEETINGAI_PARAKEET_DIR`).
//! DIR holds `<id>.wav` (16 kHz mono) with `<id>.txt` reference text (tools/hotwords/make_audio.sh).
//! Prints one JSON line per configuration and a Markdown table.
//!
//! sherpa-onnx logs hotword encoding problems to stderr and still builds the recognizer, so
//! each configuration writes a `== <label>` line to stderr first, and a configuration only
//! counts when no "Cannot find ID" or "Encode hotwords failed" line follows its marker.

use nixarchy_meetingai::speech::stt::parakeet;
use serde_json::json;
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::path::{Path, PathBuf};
use std::time::Instant;

const RATE: usize = 16_000;
/// Seconds of audio per piece for the live-sized timing, as the daemon decodes.
const PIECE_SECONDS: usize = 30;

/// Which glossary a configuration decodes with.
#[derive(Clone, Copy, PartialEq)]
enum List {
    None,
    /// 5 spoken names.
    Five,
    /// 10 spoken names and 10 distractors.
    Twenty,
    /// All 20 spoken names and 20 distractors.
    Forty,
    /// The 20 spoken names only, for the separator check.
    Names,
}

/// How the hotwords reach the recognizer.
#[derive(Clone, Copy, PartialEq)]
enum Via {
    File,
    Stream,
}

/// One configuration of the recognizer.
struct Setup {
    /// `None` is greedy search; otherwise the number of active paths.
    beam: Option<i32>,
    list: List,
    via: Via,
    /// Also decode the 30 s pieces.
    long: bool,
}

const SCORE: f32 = 1.5;
/// The per-stream hotword separator under test (the C++ side splits on it).
const SEPARATOR: &str = "/";

fn setups() -> Vec<Setup> {
    let s = |beam, list, via, long| Setup {
        beam,
        list,
        via,
        long,
    };
    let mut all = vec![
        s(None, List::None, Via::File, true),
        s(Some(1), List::None, Via::File, true),
        s(Some(4), List::None, Via::File, true),
    ];
    for beam in [1, 4] {
        for list in [List::Five, List::Twenty, List::Forty] {
            all.push(s(Some(beam), list, Via::File, list == List::Twenty));
        }
    }
    all.push(s(Some(4), List::Names, Via::File, false));
    all.push(s(Some(4), List::Names, Via::Stream, false));
    all
}

impl Setup {
    fn label(&self) -> String {
        let width = self.beam.map_or("greedy".into(), |b| format!("beam {b}"));
        let list = match self.list {
            List::None => return width,
            List::Five => "5 names",
            List::Twenty => "10 names + 10 distractors",
            List::Forty => "20 names + 20 distractors",
            List::Names => "20 names",
        };
        let via = if self.via == Via::Stream {
            " per stream"
        } else {
            ""
        };
        format!("{width} + {list}{via}")
    }

    /// The hotword phrases, and which of them are spoken names.
    fn phrases(&self, names: &[String], distractors: &[String]) -> (Vec<String>, Vec<String>) {
        let (spoken, extra) = match self.list {
            List::None => (0, 0),
            List::Five => (5, 0),
            List::Twenty => (10, 10),
            List::Forty => (20, 20),
            List::Names => (20, 0),
        };
        let spoken: Vec<String> = names.iter().take(spoken).cloned().collect();
        let mut all = spoken.clone();
        all.extend(distractors.iter().take(extra).cloned());
        (all, spoken)
    }
}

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

fn recognizer(
    model: &Path,
    setup: &Setup,
    hotwords: Option<&Path>,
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
    match setup.beam {
        None => config.decoding_method = Some("greedy_search".into()),
        Some(paths) => {
            config.decoding_method = Some("modified_beam_search".into());
            config.max_active_paths = paths;
        }
    }
    if setup.list != List::None {
        config.hotwords_file = hotwords.map(|h| h.to_string_lossy().into_owned());
        config.hotwords_score = SCORE;
        config.model_config.modeling_unit = Some("bpe".into());
        config.model_config.bpe_vocab = Some(vocab.to_string_lossy().into_owned());
    }
    OfflineRecognizer::create(&config)
}

fn decode(rec: &OfflineRecognizer, samples: &[f32], per_stream: Option<&str>) -> String {
    let stream = match per_stream {
        Some(hotwords) => rec.create_stream_with_hotwords(hotwords),
        None => rec.create_stream(),
    };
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

/// Clips joined with 0.3 s of silence into pieces of at most 30 s, as the daemon decodes,
/// each with its joined reference text.
fn live_pieces(clips: &[(Vec<f32>, String)]) -> Vec<(Vec<f32>, String)> {
    let gap = vec![0.0; RATE * 3 / 10];
    let mut pieces: Vec<(Vec<f32>, String)> = vec![(Vec::new(), String::new())];
    for (samples, reference) in clips {
        let full = pieces.last().is_some_and(|(p, _)| {
            !p.is_empty() && p.len() + gap.len() + samples.len() > PIECE_SECONDS * RATE
        });
        if full {
            pieces.push((Vec::new(), String::new()));
        }
        let (audio, text) = pieces.last_mut().expect("one piece at least");
        if !audio.is_empty() {
            audio.extend_from_slice(&gap);
            text.push(' ');
        }
        audio.extend_from_slice(samples);
        text.push_str(reference.trim());
    }
    pieces
}

fn lines(path: &Path) -> Result<Vec<String>, String> {
    Ok(std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Mentions of `phrases` heard in `hypothesis` (none of them is ever said).
fn heard(hypothesis: &str, phrases: &[Vec<String>]) -> usize {
    let h = words(hypothesis);
    phrases.iter().map(|p| occurrences(&h, p).len()).sum()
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
    let name_lines = lines(Path::new(
        &arg("--names").ok_or("--names FILE is required")?,
    ))?;
    let distractor_lines = lines(Path::new(
        &arg("--distractors").ok_or("--distractors FILE is required")?,
    ))?;
    let model = arg("--model-dir")
        .map(PathBuf::from)
        .or_else(parakeet::model_dir)
        .ok_or("no model directory")?;
    // --show N prints the first N transcripts per configuration, to check the scoring by eye.
    let show: usize = arg("--show").and_then(|n| n.parse().ok()).unwrap_or(0);
    let all_names: Vec<Vec<String>> = name_lines.iter().map(|n| words(n)).collect();
    // A fresh directory of our own: create_dir fails rather than reuse one that exists.
    let scratch = std::env::temp_dir().join(format!("hotwords-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&scratch).map_err(|e| e.to_string())?;
    let vocab = scratch.join("bpe.vocab");
    let tokens = std::fs::read_to_string(model.join("tokens.txt")).map_err(|e| e.to_string())?;
    std::fs::write(&vocab, parakeet::bpe_vocab(&tokens)).map_err(|e| e.to_string())?;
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
    if args.iter().any(|a| a == "--daemon-path") {
        let result = daemon_path(&model, &vocab, &clips, &name_lines, &all_names);
        let _ = std::fs::remove_dir_all(&scratch);
        return result;
    }
    let pieces = live_pieces(&clips);
    let long_seconds: f64 = pieces.iter().map(|(p, _)| p.len() as f64).sum::<f64>() / RATE as f64;
    println!(
        "| Configuration | Name recall (list) | Greedy on the same names | Gain | False names | Distractors heard | Other-word errors (clips) | Other-word errors (long) | RTF p95 (clips) | RTF p95 (30 s) |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    let mut greedy: Vec<String> = Vec::new();
    for setup in setups() {
        let label = setup.label();
        eprintln!("== {label}");
        let (phrases, spoken) = setup.phrases(&name_lines, &distractor_lines);
        let listed: Vec<Vec<String>> = spoken.iter().map(|n| words(n)).collect();
        let distractors: Vec<Vec<String>> =
            phrases[spoken.len()..].iter().map(|n| words(n)).collect();
        let file = scratch.join("hotwords.txt");
        std::fs::write(
            &file,
            phrases.iter().map(|n| n.clone() + "\n").collect::<String>(),
        )
        .map_err(|e| e.to_string())?;
        let joined = phrases.join(SEPARATOR);
        let (file_arg, per_stream) = match (setup.list, setup.via) {
            (List::None, _) => (None, None),
            (_, Via::File) => (Some(file.as_path()), None),
            (_, Via::Stream) => (None, Some(joined.as_str())),
        };
        let Some(rec) = recognizer(&model, &setup, file_arg, &vocab) else {
            println!("{}", json!({"setup": label, "accepted": false}));
            println!("| {label} | not accepted | | | | | | | | |");
            continue;
        };
        let (mut said, mut hit, mut false_names, mut stray) = (0, 0, 0, 0);
        let (mut other_errors, mut other_words) = (0, 0);
        let (mut base_hit, mut rtfs, mut texts) = (0, Vec::new(), Vec::new());
        for (k, (samples, reference)) in clips.iter().enumerate() {
            let start = Instant::now();
            let text = decode(&rec, samples, per_stream);
            rtfs.push(start.elapsed().as_secs_f64() / (samples.len() as f64 / RATE as f64));
            if texts.len() < show {
                eprintln!("{label}: ref {:?} hyp {:?}", reference.trim(), text);
            }
            // Other-word errors always treat every spoken name as a name, so they compare
            // across lists; recall counts only the names on this list.
            let all = score(reference, &text, &all_names);
            other_errors += all.other_errors;
            other_words += all.other_words;
            let on_list = score(reference, &text, &listed);
            said += on_list.names_said;
            hit += on_list.names_hit;
            false_names += on_list.false_names;
            stray += heard(&text, &distractors);
            if let Some(g) = greedy.get(k) {
                base_hit += score(reference, g, &listed).names_hit;
            }
            texts.push(text);
        }
        if setup.beam.is_none() {
            greedy = texts.clone();
            base_hit = hit;
        }
        let (mut long_errors, mut long_words, mut piece_rtfs) = (0, 0, Vec::new());
        if setup.long {
            for (samples, reference) in &pieces {
                let start = Instant::now();
                let text = decode(&rec, samples, per_stream);
                piece_rtfs
                    .push(start.elapsed().as_secs_f64() / (samples.len() as f64 / RATE as f64));
                let s = score(reference, &text, &all_names);
                long_errors += s.other_errors;
                long_words += s.other_words;
            }
        }
        rtfs.sort_by(f64::total_cmp);
        piece_rtfs.sort_by(f64::total_cmp);
        let pct = |a: usize, b: usize| a as f64 * 100.0 / b.max(1) as f64;
        let recall = pct(hit, said);
        let base = pct(base_hit, said);
        let wer = pct(other_errors, other_words);
        let long_wer = setup.long.then(|| pct(long_errors, long_words));
        let piece_p95 = (!piece_rtfs.is_empty()).then(|| percentile(&piece_rtfs, 0.95));
        println!(
            "{}",
            json!({"setup": label, "accepted": true, "files": clips.len(),
                   "long_seconds": long_seconds, "pieces": pieces.len(),
                   "names_said": said, "names_hit": hit, "greedy_hit": base_hit,
                   "false_names": false_names, "distractors_heard": stray,
                   "other_word_error_pct": wer, "long_other_word_error_pct": long_wer,
                   "rtf_p95_clips": percentile(&rtfs, 0.95), "rtf_p95_pieces": piece_p95})
        );
        let or_dash = |v: Option<String>| v.unwrap_or_else(|| "–".into());
        println!(
            "| {label} | {hit}/{said} ({recall:.0}%) | {base_hit}/{said} ({base:.0}%) | {:+.0} | {false_names} | {stray} | {wer:.1}% | {} | {:.3} | {} |",
            recall - base,
            or_dash(long_wer.map(|w| format!("{w:.1}%"))),
            percentile(&rtfs, 0.95),
            or_dash(piece_p95.map(|r| format!("{r:.3}"))),
        );
    }
    let _ = std::fs::remove_dir_all(&scratch);
    Ok(())
}

/// Step 5: the daemon's own path against this example's recogniser, on the same clips.
fn daemon_path(
    model: &Path,
    vocab: &Path,
    clips: &[(Vec<f32>, String)],
    names: &[String],
    all_names: &[Vec<String>],
) -> Result<(), String> {
    if parakeet::model_dir().as_deref() != Some(model) {
        return Err(
            "--daemon-path needs --model-dir to match NIXARCHY_MEETINGAI_PARAKEET_DIR".into(),
        );
    }
    let twenty: Vec<String> = names.iter().take(20).cloned().collect();
    let listed: Vec<Vec<String>> = twenty.iter().map(|n| words(n)).collect();
    let joined = twenty.join(SEPARATOR);
    let own = |beam: Option<i32>, per_stream: Option<&str>| -> Result<Vec<String>, String> {
        let setup = Setup {
            beam,
            list: if per_stream.is_some() {
                List::Names
            } else {
                List::None
            },
            via: Via::Stream,
            long: false,
        };
        let rec = recognizer(model, &setup, None, vocab).ok_or("own recognizer refused")?;
        Ok(clips
            .iter()
            .map(|(samples, _)| decode(&rec, samples, per_stream).trim().to_owned())
            .collect())
    };
    eprintln!("== own greedy");
    let own_greedy = own(None, None)?;
    eprintln!("== own beam 4 + 20 names per stream");
    let own_beam = own(Some(4), Some(&joined))?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let through_daemon = |on: bool| -> Result<Vec<String>, String> {
        parakeet::preload(on)?;
        clips
            .iter()
            .map(|(samples, _)| {
                runtime.block_on(parakeet::transcribe(
                    samples.clone(),
                    RATE as i32,
                    on.then(|| twenty.clone()),
                ))
            })
            .collect()
    };
    eprintln!("== daemon on");
    let daemon_on = through_daemon(true)?;
    eprintln!("== daemon off");
    let daemon_off = through_daemon(false)?;
    let hits = |texts: &[String]| -> (usize, usize) {
        clips
            .iter()
            .zip(texts)
            .fold((0, 0), |(said, hit), ((_, r), t)| {
                let s = score(r, t, &listed);
                (said + s.names_said, hit + s.names_hit)
            })
    };
    let (said, own_hit) = hits(&own_beam);
    let (_, daemon_hit) = hits(&daemon_on);
    let differing = own_greedy
        .iter()
        .zip(&daemon_off)
        .filter(|(a, b)| a != b)
        .count();
    let errors = |texts: &[String]| {
        let (e, w) = clips.iter().zip(texts).fold((0, 0), |(e, w), ((_, r), t)| {
            let s = score(r, t, all_names);
            (e + s.other_errors, w + s.other_words)
        });
        e as f64 * 100.0 / w.max(1) as f64
    };
    let pass = own_hit.abs_diff(daemon_hit) <= 2 && differing == 0;
    println!(
        "{}",
        json!({"mode": "daemon-path", "files": clips.len(), "names_said": said,
               "own_beam4_hit": own_hit, "daemon_on_hit": daemon_hit,
               "daemon_on_other_word_error_pct": errors(&daemon_on),
               "off_transcripts_differing_from_greedy": differing, "pass": pass})
    );
    println!(
        "daemon path: on {daemon_hit}/{said} vs own beam 4 {own_hit}/{said}; off differs from greedy on {differing} of {} clips; {}",
        clips.len(),
        if pass { "PASS" } else { "FAIL" }
    );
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
    fn lists_mix_spoken_names_and_distractors() {
        let names: Vec<String> = (0..20).map(|k| format!("N{k}")).collect();
        let extra: Vec<String> = (0..20).map(|k| format!("D{k}")).collect();
        let shape = |list| {
            let setup = Setup {
                beam: Some(1),
                list,
                via: Via::File,
                long: false,
            };
            let (all, spoken) = setup.phrases(&names, &extra);
            (
                all.len(),
                spoken.len(),
                all.iter().filter(|p| p.starts_with('D')).count(),
            )
        };
        assert_eq!(shape(List::Five), (5, 5, 0));
        assert_eq!(shape(List::Twenty), (20, 10, 10));
        assert_eq!(shape(List::Forty), (40, 20, 20));
        assert_eq!(shape(List::Names), (20, 20, 0));
        assert_eq!(shape(List::None), (0, 0, 0));
    }

    #[test]
    fn a_distractor_heard_is_counted() {
        let d = vec![words("Corvina Haldane")];
        assert_eq!(heard("ask corvina haldane and Corvina Haldane", &d), 2);
        assert_eq!(heard("ask the team", &d), 0);
    }

    #[test]
    fn clips_join_into_pieces_of_at_most_thirty_seconds() {
        let clip = (vec![0.0; RATE * 10], "Hello there.\n".to_owned());
        let pieces = live_pieces(&[clip.clone(), clip.clone(), clip.clone(), clip]);
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().all(|(p, _)| p.len() <= PIECE_SECONDS * RATE));
        assert_eq!(pieces[0].1, "Hello there. Hello there.");
    }
}
