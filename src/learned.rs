//! The lessons of the automatic switch (`engine::Lesson`) kept between
//! runs while the settings ask for it (`remember_learned`): JSON encrypted
//! with DPAPI (`CryptProtectData`, a key of the current Windows user), so
//! the file reads as noise to anyone else, on this machine or another one.
//! It lies beside the settings file ([`FILE`]).
//!
//! Writes go through a `.tmp` and a rename on a background thread, numbered
//! as the settings' are, so the last one asked for wins.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

use crate::engine::Lesson;

/// The file's name, beside the settings file.
pub const FILE: &str = "learned.bin";

/// Bound into the encryption, so another program's DPAPI data is not
/// taken for this file nor this file for its.
const ENTROPY: &[u8] = b"qswitch.learned.v1";

static WRITES: AtomicU64 = AtomicU64::new(0);
static WRITTEN: Mutex<u64> = Mutex::new(0);

/// Where the file is: beside the settings file.
pub fn path() -> Option<PathBuf> {
    let settings = crate::settings::location().file.as_ref()?;
    Some(settings.parent()?.join(FILE))
}

/// The lessons saved; none when there is no file or it cannot be read
/// (another user's, damaged).
pub fn load() -> Vec<Lesson> {
    let Some(path) = path() else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    match unprotect(&bytes).and_then(|json| serde_json::from_slice(&json).ok()) {
        Some(lessons) => lessons,
        None => {
            log::warn!("{} could not be read", path.display());
            Vec::new()
        }
    }
}

/// Save the lessons on a background thread.
pub fn save_in_background(lessons: Vec<Lesson>) {
    write_in_background(Some(lessons));
}

/// Save the lessons now, on this thread (at exit: a background write
/// could be cut short).
pub fn save(lessons: &[Lesson]) {
    write_numbered(WRITES.fetch_add(1, Ordering::SeqCst) + 1, Some(lessons));
}

/// Remove the file (remembering turned off), after any save asked before.
pub fn remove_in_background() {
    write_in_background(None);
}

fn write_in_background(lessons: Option<Vec<Lesson>>) {
    let number = WRITES.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || write_numbered(number, lessons.as_deref()));
}

/// Write the lessons (`None`: remove the file) unless a later write was
/// done already. One writer at a time: they share the temporary file.
fn write_numbered(number: u64, lessons: Option<&[Lesson]>) {
    let Some(path) = path() else {
        return;
    };
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if *written > number {
        return;
    }
    let done = match lessons {
        None => match std::fs::remove_file(&path) {
            Ok(()) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        },
        Some(lessons) => {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = path.with_extension("bin.tmp");
            serde_json::to_vec(lessons)
                .ok()
                .and_then(|json| protect(&json))
                .is_some_and(|bytes| {
                    std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &path).is_ok()
                })
        }
    };
    if done {
        *written = number;
    } else {
        log::warn!("{} not written", path.display());
    }
}

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    }
}

/// The bytes DPAPI's output blob holds, the blob freed.
fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe { LocalFree(out.pbData.cast()) };
    bytes
}

/// Encrypt for the current Windows user.
fn protect(data: &[u8]) -> Option<Vec<u8>> {
    let input = blob(data);
    let entropy = blob(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    (ok != 0).then(|| take(out))
}

/// Decrypt what [`protect`] made; `None` for anything else.
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    let input = blob(data);
    let entropy = blob(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    (ok != 0).then(|| take(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::LessonKind;

    #[test]
    fn lessons_round_trip_through_dpapi() {
        let lessons = vec![
            Lesson {
                word: "ghbdtn".into(),
                shown: "привет".into(),
                kind: LessonKind::Leave,
            },
            Lesson {
                word: "ltkf.".into(),
                shown: "дела.".into(),
                kind: LessonKind::Ending(1),
            },
        ];
        let json = serde_json::to_vec(&lessons).unwrap();
        let sealed = protect(&json).unwrap();
        // Nothing of the words is readable in the file.
        let sealed_text = String::from_utf8_lossy(&sealed);
        assert!(!sealed_text.contains("ghbdtn") && !sealed_text.contains("leave"));
        let back: Vec<Lesson> = serde_json::from_slice(&unprotect(&sealed).unwrap()).unwrap();
        assert_eq!(back, lessons);
        // Damaged, it reads as nothing.
        let mut damaged = sealed.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 0xFF;
        assert!(unprotect(&damaged).is_none());
        assert!(unprotect(b"not dpapi").is_none());
    }
}
