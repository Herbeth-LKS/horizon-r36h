//! Linked GL programs kept in a file between starts (`WGPU_GLES_PROGRAM_CACHE=<file>`, the R36H
//! port): the Mali driver keeps none, and compiling every shader is a good part of its start.
//!
//! A program is kept under a hash of its final GLSL, in a file that belongs to one driver
//! version: with another it starts empty. Records are only appended, each with a checksum, so a
//! console switched off half way through one loses that one. A binary the driver does not take is
//! compiled again.

use alloc::{format, string::String, vec, vec::Vec};
use core::hash::Hasher as _;
use std::{
    collections::{hash_map::DefaultHasher, HashMap},
    fs::File,
    io::{BufReader, Read as _, Seek as _, SeekFrom, Write as _},
    path::Path,
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

use glow::HasContext as _;

const MAGIC: &[u8; 8] = b"GLPROG1\n";
/// Key, format, length, checksum.
const HEAD: usize = 16 + 4 + 4 + 8;
/// A file grown past this starts again.
const MOST: u64 = 96 << 20;

pub(super) type Key = [u8; 16];

struct Kept {
    at: u64,
    len: u32,
    format: u32,
    sum: u64,
}

struct Store {
    file: File,
    end: u64,
    kept: HashMap<Key, Kept>,
}

#[derive(Default)]
struct Work {
    kept: (u32, Duration),
    compiled: (u32, Duration),
    written: (u32, Duration),
}

struct Programs {
    /// `None` before the first program, `Some(None)` without a file.
    store: Option<Option<Store>>,
    work: Work,
}

fn lock() -> MutexGuard<'static, Programs> {
    static PROGRAMS: OnceLock<Mutex<Programs>> = OnceLock::new();
    PROGRAMS
        .get_or_init(|| {
            Mutex::new(Programs {
                store: None,
                work: Work::default(),
            })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn hash(seed: u8, parts: &[&[u8]]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write_u8(seed);
    for part in parts {
        hasher.write_usize(part.len());
        hasher.write(part);
    }
    hasher.finish()
}

/// The key of a program made of `stages`, each its stage's number and GLSL.
pub(super) fn key(stages: &[(u8, &str)]) -> Key {
    let mut parts: Vec<&[u8]> = Vec::new();
    for (stage, source) in stages {
        parts.push(core::slice::from_ref(stage));
        parts.push(source.as_bytes());
    }
    let mut key = [0; 16];
    key[..8].copy_from_slice(&hash(1, &parts).to_le_bytes());
    key[8..].copy_from_slice(&hash(2, &parts).to_le_bytes());
    key
}

impl Store {
    fn open(path: &Path, driver: &str) -> std::io::Result<Self> {
        let mut file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let size = file.metadata()?.len();
        let mut start = MAGIC.to_vec();
        start.extend_from_slice(&(driver.len() as u32).to_le_bytes());
        start.extend_from_slice(driver.as_bytes());
        let mut found = vec![0; start.len()];
        let ours = size <= MOST && file.read_exact(&mut found).is_ok() && found == start;
        if !ours {
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&start)?;
            return Ok(Self {
                file,
                end: start.len() as u64,
                kept: HashMap::new(),
            });
        }
        let mut kept = HashMap::new();
        let mut end = start.len() as u64;
        let mut reader = BufReader::with_capacity(4096, &file);
        let mut head = [0; HEAD];
        while reader.read_exact(&mut head).is_ok() {
            let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
            let (format, len) = (word(16), word(20));
            let at = end + HEAD as u64;
            if len == 0 || at + u64::from(len) > size {
                break;
            }
            let sum = u64::from_le_bytes(head[24..32].try_into().unwrap());
            let key: Key = head[..16].try_into().unwrap();
            // A later one replaces one the driver did not take.
            kept.insert(
                key,
                Kept {
                    at,
                    len,
                    format,
                    sum,
                },
            );
            end = at + u64::from(len);
            reader.seek_relative(i64::from(len))?;
        }
        drop(reader);
        if end < size {
            file.set_len(end)?;
        }
        Ok(Self { file, end, kept })
    }

    fn get(&mut self, key: &Key) -> Option<glow::ProgramBinary> {
        let kept = self.kept.get(key)?;
        let mut buffer = vec![0; kept.len as usize];
        let read = self
            .file
            .seek(SeekFrom::Start(kept.at))
            .and_then(|_| self.file.read_exact(&mut buffer));
        let format = kept.format;
        if read.is_err() || hash(0, &[&buffer]) != kept.sum {
            self.kept.remove(key);
            return None;
        }
        Some(glow::ProgramBinary { buffer, format })
    }

    fn put(&mut self, key: Key, binary: &glow::ProgramBinary) -> std::io::Result<()> {
        let sum = hash(0, &[&binary.buffer]);
        let len = binary.buffer.len() as u32;
        let mut record = Vec::with_capacity(HEAD + binary.buffer.len());
        record.extend_from_slice(&key);
        record.extend_from_slice(&binary.format.to_le_bytes());
        record.extend_from_slice(&len.to_le_bytes());
        record.extend_from_slice(&sum.to_le_bytes());
        record.extend_from_slice(&binary.buffer);
        self.file.seek(SeekFrom::Start(self.end))?;
        self.file.write_all(&record)?;
        let at = self.end + HEAD as u64;
        self.end = at + u64::from(len);
        self.kept.insert(
            key,
            Kept {
                at,
                len,
                format: binary.format,
                sum,
            },
        );
        Ok(())
    }
}

fn open(gl: &glow::Context) -> Option<Store> {
    let path = std::env::var_os("WGPU_GLES_PROGRAM_CACHE").filter(|p| !p.is_empty())?;
    let formats = unsafe { gl.get_parameter_i32(glow::NUM_PROGRAM_BINARY_FORMATS) };
    if formats < 1 {
        log::warn!("GL: this driver gives no program binaries; shaders are compiled every start");
        return None;
    }
    let driver = unsafe {
        format!(
            "{} | {} | {}",
            gl.get_parameter_string(glow::VENDOR),
            gl.get_parameter_string(glow::RENDERER),
            gl.get_parameter_string(glow::VERSION)
        )
    };
    match Store::open(Path::new(&path), &driver) {
        Ok(store) => {
            log::info!(
                "GL: {} compiled programs kept from earlier starts ({} KiB)",
                store.kept.len(),
                store.end >> 10
            );
            Some(store)
        }
        Err(e) => {
            log::warn!("GL: programs are not kept: {e}");
            None
        }
    }
}

/// Links `program` from its kept binary. `false`: compile it.
pub(super) fn load(gl: &glow::Context, program: glow::Program, key: &Key) -> bool {
    let began = Instant::now();
    let mut programs = lock();
    let Some(store) = programs.store.get_or_insert_with(|| open(gl)) else {
        return false;
    };
    let Some(binary) = store.get(key) else {
        return false;
    };
    unsafe { gl.program_binary(program, &binary) };
    if !unsafe { gl.get_program_link_status(program) } {
        // Not left for the next error check to find.
        let _ = unsafe { gl.get_error() };
        store.kept.remove(key);
        return false;
    }
    programs.work.kept.0 += 1;
    programs.work.kept.1 += began.elapsed();
    true
}

/// Before `program` is linked: its binary will be asked for.
pub(super) fn before_link(gl: &glow::Context, program: glow::Program) {
    if matches!(lock().store, Some(Some(_))) {
        unsafe { gl.program_binary_retrievable_hint(program, true) };
    }
}

/// `program` was compiled and linked, from `began` on: keep it.
pub(super) fn keep(gl: &glow::Context, program: glow::Program, key: Key, began: Instant) {
    let mut programs = lock();
    programs.work.compiled.0 += 1;
    programs.work.compiled.1 += began.elapsed();
    let Some(Some(store)) = &mut programs.store else {
        return;
    };
    let began = Instant::now();
    let binary = unsafe { gl.get_program_binary(program) }.filter(|b| !b.buffer.is_empty());
    let Some(binary) = binary else { return };
    if let Err(e) = store.put(key, &binary) {
        log::warn!("GL: programs are no longer kept: {e}");
        programs.store = Some(None);
        return;
    }
    programs.work.written.0 += 1;
    programs.work.written.1 += began.elapsed();
}

/// What making programs took since the last call.
pub fn programs_made() -> String {
    let work = core::mem::take(&mut lock().work);
    let part = |(n, time): (u32, Duration)| (n, time.as_millis());
    let ((kept, kept_ms), (compiled, compiled_ms), (written, written_ms)) =
        (part(work.kept), part(work.compiled), part(work.written));
    format!(
        "{kept} GL programs from the file in {kept_ms} ms, {compiled} compiled in {compiled_ms} ms, \
         {written} written in {written_ms} ms"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binary(byte: u8, len: usize) -> glow::ProgramBinary {
        glow::ProgramBinary {
            buffer: vec![byte; len],
            format: 0x8F60,
        }
    }

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("gl-programs-{}-{name}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn programs_come_back_after_a_restart_with_the_same_driver_only() {
        let path = Scratch::new("restart");
        let (a, b) = (key(&[(0, "a"), (1, "b")]), key(&[(0, "ab"), (1, "")]));
        assert_ne!(a, b);
        let mut store = Store::open(&path.0, "r13").unwrap();
        store.put(a, &binary(7, 5000)).unwrap();
        store.put(b, &binary(9, 3)).unwrap();
        drop(store);
        let mut store = Store::open(&path.0, "r13").unwrap();
        let got = store.get(&a).unwrap();
        assert_eq!((got.buffer, got.format), (vec![7; 5000], 0x8F60));
        assert_eq!(store.get(&b).unwrap().buffer, [9; 3]);
        assert!(store.get(&key(&[(0, "c")])).is_none());
        drop(store);
        assert!(Store::open(&path.0, "r14").unwrap().get(&a).is_none());
        assert!(Store::open(&path.0, "r13").unwrap().get(&a).is_none());
    }

    #[test]
    fn a_torn_record_costs_only_itself() {
        let path = Scratch::new("torn");
        let (a, b, c) = (key(&[(0, "a")]), key(&[(0, "b")]), key(&[(0, "c")]));
        let mut store = Store::open(&path.0, "r13").unwrap();
        store.put(a, &binary(1, 100)).unwrap();
        store.put(b, &binary(2, 100)).unwrap();
        let end = store.end;
        store.file.set_len(end - 1).unwrap();
        drop(store);
        let mut store = Store::open(&path.0, "r13").unwrap();
        assert_eq!(store.get(&a).unwrap().buffer, [1; 100]);
        assert!(store.get(&b).is_none());
        store.put(c, &binary(3, 100)).unwrap();
        // Pages the card never got: the right length, the wrong bytes.
        let at = store.kept[&a].at;
        store.file.seek(SeekFrom::Start(at + 50)).unwrap();
        store.file.write_all(&[0; 10]).unwrap();
        drop(store);
        let mut store = Store::open(&path.0, "r13").unwrap();
        assert!(store.get(&a).is_none());
        assert_eq!(store.get(&c).unwrap().buffer, [3; 100]);
    }
}
