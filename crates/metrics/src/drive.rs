//! What kind of drive a photo is on, and how many thumbnail workers that drive takes (#983 S2).
//!
//! A spinning disk can get slower with more readers, so a drive's worker count comes from what was measured on that kind of drive, not from the core
//! count (JW's point 9; work-scheduling §11.3 "Workers"). [`kind_of`] asks Windows whether the drive pays a seek penalty (a spinning disk does) and
//! remembers the answer per drive letter; a network path, a path with no drive letter and a drive Windows will not answer for are [`DriveKind::Unknown`].
//! [`counts`] is the table: every number in it is today's behaviour until #983 S1's cold per-drive run says otherwise, and S1 replaces them.

use std::sync::atomic::{AtomicU8, Ordering::SeqCst};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    /// No seek penalty: a solid-state drive.
    Ssd,
    /// A seek penalty: a spinning disk.
    Hdd,
    /// Not answered (a network share, a path with no drive letter, a drive that would not say).
    Unknown,
}

/// The decode permits a thumbnail request may use on a drive: always at least `floor`, up to `ceiling` while the processor is healthy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    pub floor: usize,
    pub ceiling: usize,
}

/// Today's floor: the decode gate's own number of permits.
pub const FLOOR: usize = 4;
/// The ceiling on a drive thumbnails were measured on, SSD (#983 D1, slice 5 of #980: FREE to four workers and LIGHT at six, E: hot cache).
pub const SSD_MEASURED_CEILING: usize = 6;

/// How many thumbnail workers a drive takes. `measured`: the cost harness has run thumbnails on this very drive (D1's list). Everything not
/// measured keeps the floor; a spinning disk too, until S1 measures one (CALIBRATE: its row here is today's number, not a finding).
pub fn counts(kind: DriveKind, measured: bool) -> Counts {
    match (kind, measured) {
        (DriveKind::Ssd, true) | (DriveKind::Unknown, true) => Counts { floor: FLOOR, ceiling: SSD_MEASURED_CEILING },
        _ => Counts { floor: FLOOR, ceiling: FLOOR },
    }
}

/// The drive letter (upper case) a path names, whether it is spelled with back slashes, forward slashes or the extended-length `\\?\` prefix. None for a network path, a relative path and a letter with no slash after its colon.
pub fn letter_of(path: &str) -> Option<char> {
    let p = path.strip_prefix("\\\\?\\").unwrap_or(path);
    let b = p.as_bytes();
    if b.len() < 3 || b[1] != b':' || !(b[2] == b'\\' || b[2] == b'/') || !b[0].is_ascii_alphabetic() {
        return None;
    }
    Some((b[0] as char).to_ascii_uppercase())
}

const UNASKED: u8 = 0;
const SSD: u8 = 1;
const HDD: u8 = 2;
const UNKNOWN: u8 = 3;
const ASKING: u8 = 4;
static ANSWERS: [AtomicU8; 26] = [const { AtomicU8::new(UNASKED) }; 26];

/// The kind of drive `path` is on, from the answer cached for its letter. NEVER waits: opening a volume can block for seconds on a sleeping
/// spinning disk or a dead network share, so the first call for a letter starts one probe on its own thread and answers [`DriveKind::Unknown`]
/// (the floor) until that thread has the answer. Safe to call on a hot path (a permit decision), from any thread.
pub fn kind_of(path: &str) -> DriveKind {
    kind_of_with(path, probe)
}

fn kind_of_with(path: &str, probe_fn: fn(char) -> DriveKind) -> DriveKind {
    let Some(letter) = letter_of(path) else { return DriveKind::Unknown };
    let slot = &ANSWERS[(letter as u8 - b'A') as usize];
    match slot.load(SeqCst) {
        SSD => DriveKind::Ssd,
        HDD => DriveKind::Hdd,
        UNASKED => {
            if slot.compare_exchange(UNASKED, ASKING, SeqCst, SeqCst).is_ok() {
                let started = storylight_threads::spawn_named(
                    "drive-kind-probe",
                    storylight_threads::Kind::Infrastructure,
                    storylight_threads::Prio::Lower,
                    move || {
                        let code = match probe_fn(letter) {
                            DriveKind::Ssd => SSD,
                            DriveKind::Hdd => HDD,
                            DriveKind::Unknown => UNKNOWN,
                        };
                        slot.store(code, SeqCst);
                    },
                );
                if started.is_err() {
                    slot.store(UNKNOWN, SeqCst);
                }
            }
            DriveKind::Unknown
        }
        _ => DriveKind::Unknown, // asking, or asked and unanswered
    }
}

/// Ask Windows whether the drive has a seek penalty. Needs no administrator rights: the volume is opened with 0 desired access (the query asks about the device, it reads and writes nothing). Called only from the probe thread, never inline: it can block.
#[cfg(windows)]
fn probe(letter: char) -> DriveKind {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows::Win32::System::Ioctl::{PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY};
    use windows::Win32::System::IO::DeviceIoControl;

    let name: Vec<u16> = format!("\\\\.\\{letter}:").encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: plain Win32 calls on a handle opened and closed here, with buffers of the sizes passed.
    unsafe {
        let Ok(h) = CreateFileW(PCWSTR(name.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) else {
            return DriveKind::Unknown;
        };
        let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceSeekPenaltyProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
        let mut out = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        let mut got = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const _),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut out as *mut _ as *mut _),
            std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            Some(&mut got),
            None,
        )
        .is_ok();
        let _ = CloseHandle(h);
        match (ok, out.IncursSeekPenalty) {
            (true, false) => DriveKind::Ssd,
            (true, true) => DriveKind::Hdd,
            _ => DriveKind::Unknown,
        }
    }
}

#[cfg(not(windows))]
fn probe(_letter: char) -> DriveKind {
    DriveKind::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_letter_is_read_from_the_path_spellings_we_meet() {
        for p in ["E:\\Photography\\a.arw", "e:/Photography/a.arw", "\\\\?\\E:\\x\\a.arw"] {
            assert_eq!(letter_of(p), Some('E'), "{p}");
        }
        for p in ["\\\\server\\share\\a.arw", "\\\\?\\UNC\\server\\share\\a.arw", "E:a.arw", "a.arw", "", "1:\\a"] {
            assert_eq!(letter_of(p), None, "{p}");
        }
    }

    /// Until S1 measures a spinning disk, nothing but a measured drive goes above the floor: today's numbers, by kind.
    #[test]
    fn the_table_is_todays_behaviour_by_kind() {
        assert_eq!(counts(DriveKind::Ssd, true), Counts { floor: 4, ceiling: 6 });
        for kind in [DriveKind::Ssd, DriveKind::Hdd, DriveKind::Unknown] {
            assert_eq!(counts(kind, false), Counts { floor: 4, ceiling: 4 }, "{kind:?}, not measured");
        }
        assert_eq!(counts(DriveKind::Hdd, true).ceiling, 4, "a spinning disk keeps the floor until S1 measures one");
    }

    #[test]
    fn a_path_with_no_drive_is_unknown_and_never_panics() {
        assert_eq!(kind_of("\\\\server\\share\\a.arw"), DriveKind::Unknown);
        assert_eq!(kind_of("relative.arw"), DriveKind::Unknown);
    }

    fn slow_ssd(_: char) -> DriveKind {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        DriveKind::Ssd
    }

    /// A probe that blocks (a sleeping disk, a dead share) never delays the caller: it gets Unknown at once, one probe runs however many ask, and
    /// the answer is used once it arrives.
    #[test]
    fn a_slow_probe_does_not_delay_the_caller_and_its_answer_is_used_when_it_arrives() {
        let t = std::time::Instant::now();
        for _ in 0..5 {
            assert_eq!(kind_of_with("Y:\\a.arw", slow_ssd), DriveKind::Unknown);
        }
        assert!(t.elapsed() < std::time::Duration::from_millis(500), "the callers waited {:?}", t.elapsed());
        let mut got = DriveKind::Unknown;
        for _ in 0..60 {
            got = kind_of_with("y:/b.arw", slow_ssd);
            if got != DriveKind::Unknown {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(got, DriveKind::Ssd, "the cached answer arrives");
    }
}
