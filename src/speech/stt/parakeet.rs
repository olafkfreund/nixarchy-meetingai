//! In-process Parakeet TDT 0.6B v3 (INT8) through sherpa-onnx.
//!
//! One recogniser per daemon, loaded on first use (about 2.5 s, 1.1 GB) on a blocking worker.
//! Calls are serialised by a mutex: the four decode threads are the cost, a second
//! simultaneous decode would only fight for them. Long audio is decoded in 30 s pieces because
//! one pass over minutes of audio fails inside onnxruntime.
//!
//! Hotwords (#168, opt-in `parakeet_hotwords`): the recogniser then uses
//! `modified_beam_search` with a `bpe.vocab` made from `tokens.txt`, and each decode passes the
//! meeting's phrases on its own stream. Changing the mode reloads the recogniser, but only from
//! [`preload`] (recording start, Transcribe again), never in the middle of live decoding.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Mutex;

use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};

/// Seconds of audio per model pass.
const MAX_SECONDS: usize = 30;
const THREADS: i32 = 4;
const FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];

/// Active paths and per-token bonus with hotwords on (measured in #168).
const BEAM_PATHS: i32 = 4;
const HOTWORDS_SCORE: f32 = 1.5;
/// Joins the phrases of one stream; sherpa-onnx splits them on it (checked in #168).
const SEPARATOR: &str = "/";

/// Decodes samples at the given sample rate (the recogniser resamples), with the stream's
/// hotword phrases when there are any.
type Decoder = Box<dyn FnMut(i32, &[f32], &[String]) -> String + Send>;

/// The loaded decoder and whether it was built for hotwords.
struct Loaded {
    decode: Decoder,
    hotwords: bool,
}

/// The loaded decoder; tests put a fake one here.
static DECODER: Mutex<Option<Loaded>> = Mutex::new(None);
/// The model directory and reason of the last failed load; readiness stays false until the path changes.
static FAILED: Mutex<Option<(Option<PathBuf>, String)>> = Mutex::new(None);

fn model_dir_from(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Directory holding the model files (`NIXARCHY_MEETINGAI_PARAKEET_DIR`).
pub fn model_dir() -> Option<PathBuf> {
    model_dir_from(std::env::var_os("NIXARCHY_MEETINGAI_PARAKEET_DIR"))
}

/// Why the model in `dir` cannot be used, or `None` when it can.
pub fn not_ready_reason_in(dir: Option<PathBuf>) -> Option<String> {
    let Some(path) = &dir else {
        return Some("the Parakeet model directory is not set (programs.nixarchy-meetingai.parakeet.enable is off, or this build has no model); turn it on or choose Deepgram or an OpenAI-compatible server in Providers".into());
    };
    if !FILES.iter().all(|f| path.join(f).is_file()) {
        return Some(format!(
            "Parakeet model files are missing in {}",
            path.display()
        ));
    }
    let failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    failed
        .as_ref()
        .filter(|(failed_dir, _)| *failed_dir == dir)
        .map(|(_, reason)| format!("Parakeet model failed to load: {reason}"))
}

/// [`not_ready_reason_in`] for the configured directory.
pub fn not_ready_reason() -> Option<String> {
    not_ready_reason_in(model_dir())
}

/// Whether the model files are present and the last load did not fail.
pub fn model_ready_in(dir: Option<PathBuf>) -> bool {
    not_ready_reason_in(dir).is_none()
}

/// A `bpe.vocab` for sherpa-onnx's hotword encoder, made from the model's `tokens.txt`: every
/// piece at the same score, so encoding prefers the fewest, longest pieces. The shipped model
/// has no vocab of its own, and sherpa-onnx refuses phrase hotwords without one.
pub fn bpe_vocab(tokens: &str) -> String {
    pieces(tokens).map(|t| format!("{t}\t-1\n")).collect()
}

fn pieces(tokens: &str) -> impl Iterator<Item = &str> {
    tokens
        .lines()
        .filter_map(|l| l.rsplit_once(' ').map(|(t, _)| t))
        .filter(|t| !(t.starts_with('<') && t.ends_with('>')))
}

/// Characters the model can spell: those of its pieces, without the word mark, and a space.
fn spellable(tokens: &str) -> HashSet<char> {
    let mut chars: HashSet<char> = pieces(tokens).flat_map(str::chars).collect();
    chars.remove(&'\u{2581}');
    chars.insert(' ');
    chars
}

/// The phrases the model can spell, joined for one stream. A phrase with any other character is
/// dropped whole: sherpa-onnx may skip every hotword of a stream it cannot encode.
fn stream_hotwords(phrases: &[String], spellable: &HashSet<char>) -> String {
    phrases
        .iter()
        .filter(|p| !p.trim().is_empty() && p.chars().all(|c| spellable.contains(&c)))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

/// Where the generated vocab goes: the user's runtime directory, never the read-only store.
fn vocab_path() -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .ok_or("XDG_RUNTIME_DIR is not set")?;
    let dir = PathBuf::from(runtime).join("nixarchy-meetingai");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir.join("bpe.vocab"))
}

fn load(hotwords: bool) -> Result<Decoder, String> {
    let dir = model_dir().ok_or("the Parakeet model directory is not set")?;
    let path = |f: &str| Some(dir.join(f).to_string_lossy().into_owned());
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.transducer = OfflineTransducerModelConfig {
        encoder: path(FILES[0]),
        decoder: path(FILES[1]),
        joiner: path(FILES[2]),
    };
    config.model_config.tokens = path(FILES[3]);
    config.model_config.model_type = Some("nemo_transducer".into());
    config.model_config.num_threads = THREADS;
    let mut chars = HashSet::new();
    if hotwords {
        let tokens = std::fs::read_to_string(dir.join(FILES[3])).map_err(|e| e.to_string())?;
        let vocab = vocab_path()?;
        std::fs::write(&vocab, bpe_vocab(&tokens)).map_err(|e| e.to_string())?;
        chars = spellable(&tokens);
        config.decoding_method = Some("modified_beam_search".into());
        config.max_active_paths = BEAM_PATHS;
        config.hotwords_score = HOTWORDS_SCORE;
        config.model_config.modeling_unit = Some("bpe".into());
        config.model_config.bpe_vocab = Some(vocab.to_string_lossy().into_owned());
    }
    let recognizer = OfflineRecognizer::create(&config).ok_or("the model could not be created")?;
    Ok(Box::new(move |rate, samples, phrases| {
        let joined = stream_hotwords(phrases, &chars);
        let stream = if hotwords && !joined.is_empty() {
            recognizer.create_stream_with_hotwords(&joined)
        } else {
            recognizer.create_stream()
        };
        stream.accept_waveform(rate, samples);
        recognizer.decode(&stream);
        stream.get_result().map(|r| r.text).unwrap_or_default()
    }))
}

/// Fill `slot` with `loader`'s decoder for `hotwords` if empty; a decoder already loaded is used
/// whatever its mode. A greedy failure is remembered for readiness; a hotword-mode failure is
/// only returned, so turning the setting off brings Parakeet back without a restart.
fn ensure(
    slot: &mut Option<Loaded>,
    hotwords: bool,
    loader: impl FnOnce(bool) -> Result<Decoder, String>,
) -> Result<&mut Decoder, String> {
    if slot.is_none() {
        match loader(hotwords) {
            Ok(decode) => {
                *slot = Some(Loaded { decode, hotwords });
                *FAILED.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            Err(reason) => {
                if !hotwords {
                    *FAILED.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((model_dir(), reason.clone()));
                }
                return Err(format!("Parakeet model failed to load: {reason}"));
            }
        }
    }
    Ok(&mut slot.as_mut().expect("loaded above").decode)
}

/// [`ensure`], first dropping a decoder of the other mode so two models are never in memory.
fn reload(
    slot: &mut Option<Loaded>,
    hotwords: bool,
    loader: impl FnOnce(bool) -> Result<Decoder, String>,
) -> Result<(), String> {
    if slot.as_ref().is_some_and(|l| l.hotwords != hotwords) {
        *slot = None;
    }
    ensure(slot, hotwords, loader).map(|_| ())
}

/// Load the model now in the wanted mode (blocking, about 2.5 s), reloading if the loaded one
/// has the other mode. Called before live decoding starts: at recording start and at the start
/// of Transcribe again.
pub fn preload(hotwords: bool) -> Result<(), String> {
    let _decode = super::DECODE.lock().unwrap_or_else(|e| e.into_inner());
    let mut slot = DECODER.lock().unwrap_or_else(|e| e.into_inner());
    reload(&mut slot, hotwords, load)
}

/// Load the model if nothing is loaded yet, never reloading: safe while a recording decodes
/// (the dictation warm-up).
pub fn warm(hotwords: bool) -> Result<(), String> {
    let _decode = super::DECODE.lock().unwrap_or_else(|e| e.into_inner());
    let mut slot = DECODER.lock().unwrap_or_else(|e| e.into_inner());
    ensure(&mut slot, hotwords, load).map(|_| ())
}

/// Piece boundaries: at most 30 s each, cut at the quietest 100 ms of the last 2 s before a
/// boundary rather than blindly through a word.
pub(crate) fn split_points(samples: &[f32], rate: usize) -> Vec<usize> {
    let (max, window) = (rate * MAX_SECONDS, rate / 10);
    let mut cuts = vec![0];
    let mut start = 0;
    while samples.len() - start > max {
        let end = start + max;
        let from = end.saturating_sub(rate * 2).max(start);
        let mut best = (f32::MAX, end);
        let mut at = from;
        while at + window <= end {
            let energy: f32 = samples[at..at + window].iter().map(|s| s * s).sum();
            if energy < best.0 {
                best = (energy, at + window / 2);
            }
            at += window;
        }
        start = best.1;
        cuts.push(start);
    }
    cuts.push(samples.len());
    cuts
}

/// Decode `samples` (mono) piece by piece with `decode`, each piece with the same phrases.
pub(crate) fn decode_pieces(
    decode: &mut Decoder,
    rate: i32,
    samples: &[f32],
    phrases: &[String],
) -> String {
    let cuts = split_points(samples, rate.max(1) as usize);
    let parts: Vec<String> = cuts
        .windows(2)
        .map(|w| {
            decode(rate, &samples[w[0]..w[1]], phrases)
                .trim()
                .to_owned()
        })
        .filter(|text| !text.is_empty())
        .collect();
    parts.join(" ")
}

/// Transcribe mono samples at `rate` on a blocking worker. `hotwords` is `None` when the
/// setting is off, else the meeting's phrases (maybe none). A first load takes that mode; a
/// loaded decoder is used as it is and never reloaded here.
pub async fn transcribe(
    samples: Vec<f32>,
    rate: i32,
    hotwords: Option<Vec<String>>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let _decode = super::DECODE.lock().unwrap_or_else(|e| e.into_inner());
        let mut slot = DECODER.lock().unwrap_or_else(|e| e.into_inner());
        let decode = ensure(&mut slot, hotwords.is_some(), load)?;
        Ok(decode_pieces(
            decode,
            rate,
            &samples,
            hotwords.as_deref().unwrap_or_default(),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Install a fake decoder, loaded in the greedy mode (tests only).
#[cfg(test)]
pub fn set_decoder(decode: Decoder) {
    *DECODER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Loaded {
        decode,
        hotwords: false,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_audio_is_cut_at_the_quietest_moment_before_30_seconds() {
        let rate = 16_000;
        let mut signal = vec![0.1_f32; rate * 70];
        // A pause at 28.0 s..28.1 s, inside the last two seconds before the first boundary.
        signal[28 * rate..28 * rate + rate / 10].fill(0.0);
        let cuts = split_points(&signal, rate);
        assert_eq!(cuts[1], 28 * rate + rate / 20);
        assert!(cuts.windows(2).all(|w| w[1] - w[0] <= 30 * rate));
        assert_eq!(*cuts.last().unwrap(), signal.len());
        let mut sizes = Vec::new();
        let mut fake: Decoder = Box::new(move |_, piece, _| {
            sizes.push(piece.len());
            format!("p{}", sizes.len())
        });
        assert_eq!(
            decode_pieces(&mut fake, rate as i32, &signal, &[]),
            "p1 p2 p3"
        );
    }

    #[test]
    fn short_audio_is_one_piece() {
        assert_eq!(split_points(&vec![0.1; 16_000 * 30], 16_000), [0, 480_000]);
    }

    #[test]
    fn a_failed_load_is_an_error_and_reported_until_the_path_changes() {
        let mut slot: Option<Loaded> = None;
        let error = ensure(&mut slot, false, |_| Err("no memory".into()))
            .err()
            .unwrap();
        assert_eq!(error, "Parakeet model failed to load: no memory");
        assert!(slot.is_none());
        // The test process has no model directory configured, so the failure is keyed to `None`.
        assert!(not_ready_reason_in(None).is_some());
        let other = std::env::temp_dir();
        assert!(
            not_ready_reason_in(Some(other))
                .unwrap()
                .contains("missing")
        );
        let ok: Decoder = Box::new(|_, _, _| String::new());
        assert!(ensure(&mut slot, false, |_| Ok(ok)).is_ok());
        let failed = || FAILED.lock().unwrap().is_some();
        assert!(!failed());
        // A hotword-mode failure fails the call but leaves greedy Parakeet usable.
        let mut empty: Option<Loaded> = None;
        assert!(ensure(&mut empty, true, |_| Err("no vocab".into())).is_err());
        assert!(!failed());
    }

    /// A loader that records the modes it was asked for; its decoder names its mode.
    fn counting(
        calls: &std::sync::Arc<Mutex<Vec<bool>>>,
    ) -> impl FnOnce(bool) -> Result<Decoder, String> {
        let calls = calls.clone();
        move |on| {
            calls.lock().unwrap().push(on);
            Ok(Box::new(move |_, _, _| {
                if on { "beam" } else { "greedy" }.into()
            }))
        }
    }

    /// Records "dropped" when the decoder holding it is dropped.
    struct DropMark(std::sync::Arc<Mutex<Vec<&'static str>>>);
    impl Drop for DropMark {
        fn drop(&mut self) {
            self.0.lock().unwrap().push("dropped");
        }
    }

    #[test]
    fn preload_reloads_only_on_a_mode_change_and_empties_the_slot_first() {
        let calls = std::sync::Arc::new(Mutex::new(Vec::new()));
        let mut slot: Option<Loaded> = None;
        reload(&mut slot, false, counting(&calls)).unwrap();
        reload(&mut slot, false, counting(&calls)).unwrap();
        assert_eq!(*calls.lock().unwrap(), [false], "same mode: no reload");
        // Replace the greedy decoder with one that marks its drop, then switch modes.
        let order = std::sync::Arc::new(Mutex::new(Vec::new()));
        let mark = DropMark(order.clone());
        slot.as_mut().unwrap().decode = Box::new(move |_, _, _| {
            let _ = &mark;
            String::new()
        });
        let seen = order.clone();
        reload(&mut slot, true, move |on| {
            seen.lock().unwrap().push("loaded");
            Ok(Box::new(move |_, _, _| {
                if on { "beam" } else { "greedy" }.into()
            }))
        })
        .unwrap();
        assert_eq!(*order.lock().unwrap(), ["dropped", "loaded"]);
        assert!(slot.as_ref().unwrap().hotwords);
        assert_eq!((slot.as_mut().unwrap().decode)(16_000, &[], &[]), "beam");
    }

    #[test]
    fn ensure_never_reloads_a_loaded_decoder_and_a_first_load_takes_the_asked_mode() {
        let calls = std::sync::Arc::new(Mutex::new(Vec::new()));
        let mut slot: Option<Loaded> = None;
        let decode = ensure(&mut slot, true, counting(&calls)).unwrap();
        assert_eq!(decode(16_000, &[], &[]), "beam");
        let decode = ensure(&mut slot, false, counting(&calls)).unwrap();
        assert_eq!(
            decode(16_000, &[], &[]),
            "beam",
            "live decoding keeps the loaded mode"
        );
        assert_eq!(*calls.lock().unwrap(), [true]);
    }

    #[test]
    fn the_vocab_keeps_pieces_and_drops_special_tokens() {
        let v = bpe_vocab("<unk> 0\n\u{2581}K 430\nira 7\n<|en|> 9\n");
        assert_eq!(v, "\u{2581}K\t-1\nira\t-1\n");
    }

    #[test]
    fn phrases_the_model_cannot_spell_are_dropped_whole() {
        let chars = spellable("<unk> 0\n\u{2581}In 1\nes 2\nR 3\nao 4\n");
        let phrases: Vec<String> = ["Ines", "Rao", "Ines \u{1F600}", "\u{738B}", "Ines Rao", " "]
            .iter()
            .map(|p| p.to_string())
            .collect();
        assert_eq!(stream_hotwords(&phrases, &chars), "Ines/Rao/Ines Rao");
        assert_eq!(stream_hotwords(&[], &chars), "");
    }

    #[test]
    fn model_dir_ignores_empty_values() {
        assert_eq!(model_dir_from(Some("".into())), None);
        assert_eq!(model_dir_from(Some("/m".into())), Some(PathBuf::from("/m")));
    }
}
