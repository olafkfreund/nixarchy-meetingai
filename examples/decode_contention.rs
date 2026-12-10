//! How long a live Parakeet decode waits while Transcribe again runs (#174).
//!
//! Usage: NIXARCHY_MEETINGAI_PARAKEET_DIR=<model> decode_contention --audio DIR
//! DIR holds 16 kHz mono `*.wav` clips (tools/hotwords/make_audio.sh). The clips are joined into
//! 5 s "live" pieces and 15 s "batch" pieces (the batch splitter's longest utterance). Phase A
//! times 12 live decodes alone, 1 s apart; phase B times 12 more while a task decodes batch
//! pieces back to back, as `retranscribe_run` does, and counts the batch pieces finished during
//! each live wait. Both go through the daemon's own `parakeet::transcribe` and its lock.
//! Run once, with nothing recording: it uses the model's four threads for about a minute.

use nixarchy_meetingai::speech::stt::parakeet;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const RATE: usize = 16_000;
const SAMPLES: usize = 12;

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

/// Consecutive pieces of `seconds` cut from `audio`, wrapping round to make `count`.
fn pieces(audio: &[f32], seconds: usize, count: usize) -> Vec<Vec<f32>> {
    let len = seconds * RATE;
    (0..count)
        .map(|k| {
            (0..len)
                .map(|i| audio[(k * len + i) % audio.len()])
                .collect()
        })
        .collect()
}

/// The value at quantile `q` of `values` (nearest rank).
fn quantile(values: &[f64], q: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

async fn timed(piece: Vec<f32>) -> Result<f64, String> {
    let began = Instant::now();
    parakeet::transcribe(piece, RATE as i32, None).await?;
    Ok(began.elapsed().as_secs_f64())
}

async fn run(dir: PathBuf) -> Result<serde_json::Value, String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .collect();
    paths.sort();
    let mut audio = Vec::new();
    for path in &paths {
        audio.extend(read_wav(path)?);
        audio.extend(std::iter::repeat_n(0.0, RATE * 3 / 10));
    }
    if audio.is_empty() {
        return Err(format!("no .wav clips in {}", dir.display()));
    }
    let live = pieces(&audio, 5, SAMPLES * 2);
    let batch = pieces(&audio[audio.len() / 2..], 15, 8);
    timed(live[0].clone()).await?; // load the model (about 2.5 s) outside the timings

    let mut alone = Vec::new();
    for piece in &live[..SAMPLES] {
        alone.push(timed(piece.clone()).await?);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    let done = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let (done, stop) = (done.clone(), stop.clone());
        tokio::spawn(async move {
            let mut k = 0;
            while !stop.load(Ordering::Relaxed) {
                if parakeet::transcribe(batch[k % batch.len()].clone(), RATE as i32, None)
                    .await
                    .is_ok()
                {
                    done.fetch_add(1, Ordering::Relaxed);
                }
                k += 1;
                tokio::task::yield_now().await;
            }
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (mut busy, mut behind) = (Vec::new(), Vec::new());
    for piece in &live[SAMPLES..] {
        let before = done.load(Ordering::Relaxed);
        busy.push(timed(piece.clone()).await?);
        behind.push(done.load(Ordering::Relaxed) - before);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    stop.store(true, Ordering::Relaxed);
    worker.await.map_err(|e| e.to_string())?;
    Ok(json!({
        "live_seconds": 5,
        "batch_seconds": 15,
        "samples": SAMPLES,
        "alone": {"p50": quantile(&alone, 0.5), "p95": quantile(&alone, 0.95)},
        "with_batch": {"p50": quantile(&busy, 0.5), "p95": quantile(&busy, 0.95)},
        "p95_increase": quantile(&busy, 0.95) - quantile(&alone, 0.95),
        "most_batch_pieces_during_one_wait": behind.iter().max(),
        "batch_pieces_during_each_wait": behind,
    }))
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let dir = match (args.next().as_deref(), args.next()) {
        (Some("--audio"), Some(dir)) => PathBuf::from(dir),
        _ => return Err("usage: decode_contention --audio DIR".into()),
    };
    if parakeet::model_dir().is_none() {
        return Err("set NIXARCHY_MEETINGAI_PARAKEET_DIR to the model directory".into());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let report = runtime.block_on(run(dir))?;
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantile_takes_the_nearest_rank() {
        let v = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(quantile(&v, 0.5), 2.0);
        assert_eq!(quantile(&v, 0.95), 4.0);
    }

    #[test]
    fn pieces_wrap_round_the_audio() {
        let audio: Vec<f32> = (0..RATE * 3).map(|i| i as f32).collect();
        let p = pieces(&audio, 2, 2);
        assert_eq!(p[1][0], (2 * RATE) as f32);
        assert_eq!(p[1][RATE], 0.0);
    }
}
