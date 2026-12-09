//! Measures sherpa-onnx hotwords for the Parakeet model (#136): greedy decoding (today),
//! `modified_beam_search` without hotwords, and with the name list as hotwords at two scores.
//! Prints one JSON line per configuration and a Markdown table.
//! Usage: hotwords_eval --audio DIR --names FILE [--model-dir DIR]
//! DIR holds `<id>.wav` (16 kHz mono) with `<id>.txt` reference text (tools/hotwords/make_audio.sh).

use nixarchy_meetingai::speech::stt::parakeet;
use serde_json::json;
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::path::{Path, PathBuf};
use std::time::Instant;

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

fn find(hay: &[String], needle: &[String]) -> Option<usize> {
    (!needle.is_empty() && hay.len() >= needle.len())
        .then(|| hay.windows(needle.len()).position(|w| w == needle))
        .flatten()
}

fn levenshtein(a: &[String], b: &[String]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            cur.push(
                (prev[j] + usize::from(x != y))
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

#[derive(Debug, Default, PartialEq)]
struct Score {
    names_said: usize,
    names_hit: usize,
    false_names: usize,
    other_errors: usize,
    other_words: usize,
}

/// Name recall (all of a name's words in order), names heard but not said, and word errors on
/// the words that are not names.
fn score(reference: &str, hypothesis: &str, names: &[Vec<String>]) -> Score {
    let (mut r, mut h) = (words(reference), words(hypothesis));
    let mut s = Score::default();
    for name in names {
        let said = find(&r, name);
        let heard = find(&h, name);
        if said.is_some() {
            s.names_said += 1;
            s.names_hit += usize::from(heard.is_some());
        } else if heard.is_some() {
            s.false_names += 1;
        }
        // Names leave both sides before the error rate, so it counts only the other words.
        for side in [&mut r, &mut h] {
            while let Some(at) = find(side, name) {
                side.drain(at..at + name.len());
            }
        }
    }
    s.other_errors = levenshtein(&r, &h);
    s.other_words = r.len();
    s
}

fn recognizer(model: &Path, setup: &Setup, hotwords: &Path) -> Result<OfflineRecognizer, String> {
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
    }
    OfflineRecognizer::create(&config).ok_or_else(|| "the recognizer could not be created".into())
}

fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    if spec.sample_rate != 16_000 || spec.channels != 1 || spec.bits_per_sample != 16 {
        return Err(format!("{}: want 16 kHz mono 16-bit", path.display()));
    }
    reader
        .samples::<i16>()
        .map(|s| s.map(|v| f32::from(v) / 32768.0).map_err(|e| e.to_string()))
        .collect()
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
    let name_lines: Vec<String> = std::fs::read_to_string(&names_file)
        .map_err(|e| e.to_string())?
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let names: Vec<Vec<String>> = name_lines.iter().map(|n| words(n)).collect();
    // sherpa-onnx hotwords: one phrase per line, upper case for BPE models.
    let hotwords = std::env::temp_dir().join(format!("hotwords-{}.txt", std::process::id()));
    std::fs::write(
        &hotwords,
        name_lines
            .iter()
            .map(|n| n.to_uppercase() + "\n")
            .collect::<String>(),
    )
    .map_err(|e| e.to_string())?;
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
    println!(
        "| Configuration | Accepted | Name recall | False names | WER (other words) | RTF median | RTF p95 |"
    );
    println!("|---|---|---|---|---|---|---|");
    for setup in &SETUPS {
        let Ok(rec) = recognizer(&model, setup, &hotwords) else {
            println!("{}", json!({"setup": setup.label, "accepted": false}));
            println!("| {} | no | | | | | |", setup.label);
            continue;
        };
        let mut total = Score::default();
        let mut rtfs = Vec::new();
        for (samples, reference) in &clips {
            let start = Instant::now();
            let stream = rec.create_stream();
            stream.accept_waveform(16_000, samples);
            rec.decode(&stream);
            let text = stream.get_result().map(|r| r.text).unwrap_or_default();
            rtfs.push(start.elapsed().as_secs_f64() / (samples.len() as f64 / 16_000.0));
            let s = score(reference, &text, &names);
            total.names_said += s.names_said;
            total.names_hit += s.names_hit;
            total.false_names += s.false_names;
            total.other_errors += s.other_errors;
            total.other_words += s.other_words;
        }
        rtfs.sort_by(f64::total_cmp);
        let recall = total.names_hit as f64 / total.names_said.max(1) as f64;
        let wer = total.other_errors as f64 / total.other_words.max(1) as f64;
        let (median, p95) = (percentile(&rtfs, 0.5), percentile(&rtfs, 0.95));
        println!(
            "{}",
            json!({"setup": setup.label, "accepted": true, "files": clips.len(), "names_said": total.names_said,
                   "names_hit": total.names_hit, "false_names": total.false_names, "wer_other": wer,
                   "rtf_median": median, "rtf_p95": p95})
        );
        println!(
            "| {} | yes | {}/{} ({:.0}%) | {} | {:.1}% | {:.3} | {:.3} |",
            setup.label,
            total.names_hit,
            total.names_said,
            recall * 100.0,
            total.false_names,
            wer * 100.0,
            median,
            p95
        );
    }
    let _ = std::fs::remove_file(&hotwords);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<Vec<String>> {
        ["Kiran Rao", "Quorvex"].iter().map(|n| words(n)).collect()
    }

    #[test]
    fn an_exact_name_is_a_hit_and_other_words_score_zero_errors() {
        let s = score(
            "Ask Kiran Rao about Quorvex.",
            "ask kiran rao about quorvex",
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
        let s = score("Ask Kiran Rao.", "Ask Karan Rao.", &names());
        assert_eq!((s.names_said, s.names_hit), (1, 0));
    }

    #[test]
    fn a_name_heard_but_not_said_is_false() {
        let s = score("Ask the team.", "Ask Quorvex team.", &names());
        assert_eq!((s.names_said, s.false_names), (0, 1));
    }

    #[test]
    fn other_word_errors_are_counted_without_the_names() {
        let s = score(
            "Kiran Rao will send the plan",
            "Kiran Rao will sent plan",
            &names(),
        );
        assert_eq!((s.other_errors, s.other_words), (2, 4));
    }
}
