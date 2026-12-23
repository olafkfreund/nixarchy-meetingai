//! Meeting audio kept for a short time, encrypted, to transcribe again (#131).
//!
//! Each meeting's audio is a folder of 60-second chunks under `<data dir>/audio/<meeting>/`.
//! A chunk is `MAAU`, a version byte and the chunk's start offset (all authenticated as
//! associated data), a 12-byte nonce, then AES-256-GCM over 16-bit little-endian PCM: 16 kHz
//! stereo, mic left and system right. The key is `audio.key` beside the database.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};

use crate::core::security::files::open_private;

const MAGIC: &[u8; 4] = b"MAAU";
const VERSION: u8 = 1;
/// Interleaved stereo samples per chunk: 60 s at 16 kHz, two channels.
const CHUNK_SAMPLES: usize = crate::audio::SAMPLE_RATE as usize * 60 * 2;
const MANIFEST: &str = "manifest";
/// Magic, version and offset.
const HEADER: usize = 13;
/// What a chunk file holds besides its samples: header, nonce and authentication tag.
const OVERHEAD: u64 = HEADER as u64 + 12 + 16;

/// One decrypted chunk: where it starts in the meeting, and its interleaved samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub offset: f64,
    pub samples: Vec<f32>,
}

/// The kept-audio folder and its key.
pub struct AudioStore {
    root: PathBuf,
    key: [u8; 32],
}

fn refuse(what: &str) -> io::Error {
    io::Error::other(what.to_owned())
}

/// A real directory (never a link) at `path`, created 0700 when missing.
fn private_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(refuse("audio folder is a link")),
        Ok(meta) if !meta.is_dir() => Err(refuse("audio folder is not a directory")),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(path)
        }
        Err(e) => Err(e),
    }
}

impl AudioStore {
    /// The store under `data_dir`, making the folder and the key on first use.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let root = data_dir.join("audio");
        private_dir(&root)?;
        let key_path = data_dir.join("audio.key");
        let key = if key_path.exists() {
            let mut file = open_private(&key_path, false)?;
            if file.metadata()?.len() != 32 {
                return Err(refuse("audio key has the wrong length"));
            }
            let mut key = [0; 32];
            file.read_exact(&mut key)?;
            key
        } else {
            let key: [u8; 32] = rand::random();
            let mut file = open_private(&key_path, true)?;
            file.write_all(&key)?;
            file.sync_all()?;
            key
        };
        Ok(Self { root, key })
    }

    /// The meeting's folder, only for a UUID meeting id, never a link, inside the root.
    fn meeting_dir(&self, meeting: &str, create: bool) -> io::Result<PathBuf> {
        let id = uuid::Uuid::parse_str(meeting).map_err(|_| refuse("not a meeting id"))?;
        private_dir(&self.root)?;
        let dir = self.root.join(id.to_string());
        if create {
            private_dir(&dir)?;
        } else if let Ok(meta) = fs::symlink_metadata(&dir)
            && (meta.file_type().is_symlink() || !meta.is_dir())
        {
            return Err(refuse("meeting audio folder is not a directory"));
        }
        Ok(dir)
    }

    fn seal(&self, offset: f64, plain: &[u8]) -> io::Result<Vec<u8>> {
        let mut header = Vec::with_capacity(13);
        header.extend_from_slice(MAGIC);
        header.push(VERSION);
        header.extend_from_slice(&offset.to_le_bytes());
        let nonce: [u8; 12] = rand::random();
        let sealed = Aes256Gcm::new(&self.key.into())
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plain,
                    aad: &header,
                },
            )
            .map_err(|_| refuse("could not encrypt audio"))?;
        let mut out = header;
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    fn open_sealed(&self, bytes: &[u8]) -> io::Result<(f64, Vec<u8>)> {
        if bytes.len() < 25 || &bytes[..4] != MAGIC || bytes[4] != VERSION {
            return Err(refuse("not a kept-audio chunk"));
        }
        let (header, rest) = bytes.split_at(13);
        let offset = f64::from_le_bytes(header[5..13].try_into().expect("8 bytes"));
        let (nonce, sealed) = rest.split_at(12);
        let nonce: [u8; 12] = nonce.try_into().expect("12 bytes");
        let plain = Aes256Gcm::new(&self.key.into())
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: header,
                },
            )
            .map_err(|_| refuse("kept audio failed to decrypt"))?;
        Ok((offset, plain))
    }

    /// A writer that appends to the meeting's audio, its first chunk starting at `offset_s`.
    pub fn writer(self: &Arc<Self>, meeting: &str, offset_s: f64) -> io::Result<Writer> {
        let dir = self.meeting_dir(meeting, true)?;
        let next = self.chunk_paths_in(&dir)?.len();
        Ok(Writer {
            store: Arc::clone(self),
            meeting: meeting.to_owned(),
            dir,
            next,
            offset: offset_s,
            buffer: Vec::with_capacity(CHUNK_SAMPLES),
        })
    }

    fn chunk_paths_in(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
        let mut paths: Vec<(usize, PathBuf)> = match fs::read_dir(dir) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let n = name.strip_suffix(".chunk")?.parse().ok()?;
                    Some((n, e.path()))
                })
                .collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        paths.sort();
        Ok(paths.into_iter().map(|(_, p)| p).collect())
    }

    /// The (start, end) seconds each chunk covers, from its header and size: nothing is decrypted.
    pub fn spans(&self, meeting: &str) -> io::Result<Vec<(f64, f64)>> {
        let dir = self.meeting_dir(meeting, false)?;
        self.chunk_paths_in(&dir)?
            .iter()
            .map(|path| {
                let mut file = open_private(path, false)?;
                let mut header = [0; HEADER];
                file.read_exact(&mut header)?;
                let sealed = file.metadata()?.len().checked_sub(OVERHEAD);
                if &header[..4] != MAGIC || header[4] != VERSION {
                    return Err(refuse("not a kept-audio chunk"));
                }
                let bytes = sealed.ok_or_else(|| refuse("not a kept-audio chunk"))?;
                let start = f64::from_le_bytes(header[5..].try_into().expect("8 bytes"));
                let seconds = bytes as f64 / 4.0 / f64::from(crate::audio::SAMPLE_RATE);
                Ok((start, start + seconds))
            })
            .collect()
    }

    #[cfg(test)]
    pub fn folder_for_test(&self, meeting: &str) -> PathBuf {
        self.meeting_dir(meeting, false).unwrap()
    }

    /// How many chunks the meeting's audio has.
    pub fn chunk_count(&self, meeting: &str) -> usize {
        self.meeting_dir(meeting, false)
            .and_then(|dir| self.chunk_paths_in(&dir))
            .map_or(0, |p| p.len())
    }

    /// Whether any audio is kept for the meeting.
    pub fn has(&self, meeting: &str) -> bool {
        self.meeting_dir(meeting, false)
            .and_then(|dir| self.chunk_paths_in(&dir))
            .is_ok_and(|p| !p.is_empty())
    }

    /// The meeting's chunks in order, decrypted one at a time as the caller reads them.
    pub fn chunks<'a>(
        &'a self,
        meeting: &str,
    ) -> io::Result<impl Iterator<Item = io::Result<Chunk>> + 'a> {
        let dir = self.meeting_dir(meeting, false)?;
        let paths = self.chunk_paths_in(&dir)?;
        Ok(paths.into_iter().map(move |path| {
            let mut file = open_private(&path, false)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            let (offset, plain) = self.open_sealed(&bytes)?;
            let samples = plain
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                .collect();
            Ok(Chunk { offset, samples })
        }))
    }

    /// Mark the meeting's audio as not covering the whole meeting; it never becomes whole again.
    pub fn mark_incomplete(&self, meeting: &str) -> io::Result<()> {
        let dir = self.meeting_dir(meeting, true)?;
        let sealed = self.seal(0.0, &[0])?;
        let mut file = open_private(&dir.join(MANIFEST), false)?;
        file.set_len(0)?;
        file.write_all(&sealed)?;
        file.sync_all()
    }

    /// Whether the kept audio covers the whole meeting (no incomplete mark).
    pub fn complete(&self, meeting: &str) -> bool {
        let Ok(dir) = self.meeting_dir(meeting, false) else {
            return false;
        };
        let path = dir.join(MANIFEST);
        if fs::symlink_metadata(&path).is_err() {
            return true;
        }
        let mut bytes = Vec::new();
        let read = open_private(&path, false).and_then(|mut f| f.read_to_end(&mut bytes));
        // An unreadable mark counts as incomplete: never re-transcribe on doubt.
        read.is_ok()
            && self
                .open_sealed(&bytes)
                .is_ok_and(|(_, plain)| plain == [1])
    }

    /// Delete one meeting's audio.
    pub fn delete(&self, meeting: &str) -> io::Result<()> {
        let dir = self.meeting_dir(meeting, false)?;
        match fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Delete every meeting's audio. One meeting that cannot be deleted does not stop the
    /// others; the first error is returned after the rest are done.
    pub fn delete_all(&self) -> io::Result<()> {
        let mut first = Ok(());
        for meeting in self.meetings()? {
            if let Err(e) = self.delete(&meeting) {
                first = first.and(Err(e));
            }
        }
        first
    }

    /// The meeting ids that have a kept-audio folder, sorted.
    pub fn meetings(&self) -> io::Result<Vec<String>> {
        private_dir(&self.root)?;
        let mut ids: Vec<String> = fs::read_dir(&self.root)?
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| uuid::Uuid::parse_str(name).is_ok())
            .collect();
        ids.sort();
        Ok(ids)
    }

    /// Delete audio older than `keep`, counted from the meeting's end, or from its last chunk
    /// when the meeting has no end (a crash). `end_of` gives None for a meeting that no longer
    /// exists (its audio goes at once) and Some(None) for one without an end. Live meetings
    /// are never touched. Returns the meetings deleted.
    pub fn sweep(
        &self,
        now: SystemTime,
        keep: Duration,
        live: &HashSet<String>,
        end_of: impl Fn(&str) -> Option<Option<SystemTime>>,
    ) -> io::Result<Vec<String>> {
        let mut deleted = Vec::new();
        let mut first = Ok(());
        for meeting in self.meetings()? {
            if live.contains(&meeting) {
                continue;
            }
            let expired = match end_of(&meeting) {
                None => true,
                Some(end) => {
                    let since = end.or_else(|| self.last_written(&meeting));
                    since.is_none_or(|t| now.duration_since(t).is_ok_and(|age| age >= keep))
                }
            };
            if expired {
                // One that cannot be deleted does not stop the others.
                match self.delete(&meeting) {
                    Ok(()) => deleted.push(meeting),
                    Err(e) => first = first.and(Err(e)),
                }
            }
        }
        first.map(|()| deleted)
    }

    fn last_written(&self, meeting: &str) -> Option<SystemTime> {
        let dir = self.meeting_dir(meeting, false).ok()?;
        self.chunk_paths_in(&dir)
            .ok()?
            .iter()
            .filter_map(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
            .max()
    }
}

/// Appends a recording's audio to its meeting, one encrypted chunk per minute.
pub struct Writer {
    store: Arc<AudioStore>,
    meeting: String,
    dir: PathBuf,
    next: usize,
    /// Meeting time, in seconds, where the buffered audio starts.
    offset: f64,
    buffer: Vec<i16>,
}

impl Writer {
    /// The meeting this writer keeps audio for.
    pub fn meeting(&self) -> &str {
        &self.meeting
    }

    /// Add interleaved stereo samples; full chunks are written as they fill.
    pub fn push(&mut self, samples: &[f32]) -> io::Result<()> {
        for s in samples {
            self.buffer
                .push((s.clamp(-1.0, 1.0) * 32767.0).round() as i16);
            if self.buffer.len() == CHUNK_SAMPLES {
                self.write()?;
            }
        }
        Ok(())
    }

    /// Write the short last chunk.
    pub fn finish(mut self) -> io::Result<()> {
        if !self.buffer.is_empty() {
            self.write()?;
        }
        Ok(())
    }

    fn write(&mut self) -> io::Result<()> {
        let plain: Vec<u8> = self.buffer.iter().flat_map(|s| s.to_le_bytes()).collect();
        let sealed = self.store.seal(self.offset, &plain)?;
        let path = self.dir.join(format!("{}.chunk", self.next));
        let mut file = open_private(&path, true)?;
        file.write_all(&sealed)?;
        file.sync_all()?;
        self.next += 1;
        self.offset += self.buffer.len() as f64 / 2.0 / f64::from(crate::audio::SAMPLE_RATE);
        self.buffer.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn data_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nm-audio-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn meeting() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    /// Samples that survive the trip through 16-bit PCM exactly.
    fn pcm(n: usize, seed: i32) -> Vec<f32> {
        (0..n)
            .map(|i| f32::from(((i as i32 * 37 + seed) % 2000 - 1000) as i16 * 16) / 32768.0)
            .collect()
    }

    #[test]
    fn samples_round_trip_across_a_reopen_in_order_with_offsets() {
        let dir = data_dir();
        let store = Arc::new(AudioStore::open(&dir).unwrap());
        let m = meeting();
        let first = pcm(CHUNK_SAMPLES + 3_200, 1);
        let mut writer = store.writer(&m, 0.0).unwrap();
        writer.push(&first).unwrap();
        writer.finish().unwrap();
        // A resumed meeting appends.
        let second = pcm(1_600, 7);
        let mut writer = store.writer(&m, 75.0).unwrap();
        writer.push(&second).unwrap();
        writer.finish().unwrap();
        let reopened = AudioStore::open(&dir).unwrap();
        let chunks: Vec<Chunk> = reopened.chunks(&m).unwrap().map(Result::unwrap).collect();
        assert_eq!(chunks.len(), 3);
        assert_eq!(
            chunks.iter().map(|c| c.offset).collect::<Vec<_>>(),
            [0.0, 60.0, 75.0]
        );
        let all: Vec<f32> = chunks.into_iter().flat_map(|c| c.samples).collect();
        assert_eq!(all, [first, second].concat());
        assert!(reopened.has(&m) && reopened.complete(&m));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn chunks_are_encrypted_private_and_tamper_evident() {
        let dir = data_dir();
        let store = Arc::new(AudioStore::open(&dir).unwrap());
        let m = meeting();
        let samples = pcm(3_200, 3);
        let mut writer = store.writer(&m, 0.0).unwrap();
        writer.push(&samples).unwrap();
        writer.finish().unwrap();
        let path = dir.join("audio").join(&m).join("0.chunk");
        let bytes = fs::read(&path).unwrap();
        let plain: Vec<u8> = samples
            .iter()
            .flat_map(|s| ((s * 32767.0).round() as i16).to_le_bytes())
            .collect();
        assert!(!bytes.windows(64).any(|w| plain.windows(64).any(|p| p == w)));
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir.join("audio")), 0o700);
        assert_eq!(mode(&dir.join("audio").join(&m)), 0o700);
        assert_eq!(mode(&dir.join("audio.key")), 0o600);
        // A changed byte, or a changed offset, fails to decrypt.
        let mut flipped = bytes.clone();
        *flipped.last_mut().unwrap() ^= 1;
        fs::write(&path, &flipped).unwrap();
        assert!(store.chunks(&m).unwrap().next().unwrap().is_err());
        let mut moved = bytes;
        moved[5] ^= 1;
        fs::write(&path, &moved).unwrap();
        assert!(store.chunks(&m).unwrap().next().unwrap().is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn links_and_odd_ids_are_refused_and_nothing_outside_is_touched() {
        let dir = data_dir();
        let outside = data_dir();
        fs::write(outside.join("keep.txt"), "kept").unwrap();
        // A linked meeting folder.
        let store = Arc::new(AudioStore::open(&dir).unwrap());
        let m = meeting();
        std::os::unix::fs::symlink(&outside, dir.join("audio").join(&m)).unwrap();
        assert!(store.writer(&m, 0.0).is_err());
        assert!(store.chunks(&m).is_err());
        assert!(store.delete(&m).is_err());
        // A real meeting after a bad entry is still deleted, by both delete_all and the sweep.
        let first = "00000000-0000-4000-8000-000000000000";
        std::os::unix::fs::symlink(&outside, dir.join("audio").join(first)).unwrap();
        let real = meeting();
        let mut w = store.writer(&real, 0.0).unwrap();
        w.push(&[0.0; 3200]).unwrap();
        w.finish().unwrap();
        assert!(store.has(&real));
        assert!(store.delete_all().is_err());
        assert!(!store.has(&real));
        let mut w = store.writer(&real, 0.0).unwrap();
        w.push(&[0.0; 3200]).unwrap();
        w.finish().unwrap();
        assert!(
            store
                .sweep(SystemTime::now(), Duration::ZERO, &HashSet::new(), |_| None)
                .is_err()
        );
        assert!(!store.has(&real));
        assert_eq!(
            fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "kept"
        );
        // An id that is not a UUID never becomes a path.
        assert!(store.writer("../escape", 0.0).is_err());
        assert!(store.delete("..").is_err());
        // A linked audio root.
        let linked = data_dir();
        std::os::unix::fs::symlink(&outside, linked.join("audio")).unwrap();
        assert!(AudioStore::open(&linked).is_err());
        assert_eq!(
            fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "kept"
        );
        for d in [dir, outside, linked] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn spans_match_the_decrypted_chunks_across_a_resume() {
        let dir = data_dir();
        let store = Arc::new(AudioStore::open(&dir).unwrap());
        let m = meeting();
        for (offset, frames) in [(0.0, 16_000 * 61), (75.5, 8_000)] {
            let mut writer = store.writer(&m, offset).unwrap();
            writer.push(&vec![0.1; frames * 2]).unwrap();
            writer.finish().unwrap();
        }
        let decrypted: Vec<(f64, f64)> = store
            .chunks(&m)
            .unwrap()
            .map(|c| {
                let c = c.unwrap();
                (c.offset, c.offset + c.samples.len() as f64 / 2.0 / 16_000.0)
            })
            .collect();
        assert_eq!(decrypted, [(0.0, 60.0), (60.0, 61.0), (75.5, 76.0)]);
        assert_eq!(store.spans(&m).unwrap(), decrypted);
        fs::write(store.folder_for_test(&m).join("1.chunk"), b"short").unwrap();
        assert!(store.spans(&m).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn incomplete_audio_stays_incomplete() {
        let dir = data_dir();
        let store = Arc::new(AudioStore::open(&dir).unwrap());
        let m = meeting();
        let mut writer = store.writer(&m, 0.0).unwrap();
        writer.push(&pcm(1_600, 1)).unwrap();
        writer.finish().unwrap();
        assert!(store.complete(&m));
        store.mark_incomplete(&m).unwrap();
        assert!(!store.complete(&m));
        let mut writer = store.writer(&m, 30.0).unwrap();
        writer.push(&pcm(1_600, 2)).unwrap();
        writer.finish().unwrap();
        assert!(!store.complete(&m));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_sweep_keeps_recent_and_live_audio_and_deletes_expired_and_orphaned() {
        let dir = data_dir();
        let store = Arc::new(AudioStore::open(&dir).unwrap());
        let [old, recent, live, orphan, crashed] =
            [meeting(), meeting(), meeting(), meeting(), meeting()];
        for m in [&old, &recent, &live, &orphan, &crashed] {
            let mut writer = store.writer(m, 0.0).unwrap();
            writer.push(&pcm(320, 1)).unwrap();
            writer.finish().unwrap();
        }
        let now = SystemTime::now();
        let day = Duration::from_secs(24 * 3600);
        let live_set = HashSet::from([live.clone()]);
        let deleted = store
            .sweep(now, day, &live_set, |m| {
                if *m == old || *m == live {
                    Some(Some(now - 2 * day))
                } else if *m == recent {
                    Some(Some(now - Duration::from_secs(3600)))
                } else if *m == crashed {
                    Some(None) // no end: counted from its last chunk, written just now
                } else {
                    None
                }
            })
            .unwrap();
        let mut deleted = deleted;
        deleted.sort();
        let mut want = vec![old.clone(), orphan.clone()];
        want.sort();
        assert_eq!(deleted, want);
        assert!(store.has(&recent) && store.has(&live) && store.has(&crashed));
        assert!(!store.has(&old) && !store.has(&orphan));
        // delete_all clears the rest.
        store.delete_all().unwrap();
        assert!(store.meetings().unwrap().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
