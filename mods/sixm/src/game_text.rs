//! The game's own texts (labels), with other words: what a resource needs
//! to name an app of its own in the game's phone, or put its words in a
//! screen it borrows.
//!
//! The title keeps each loaded text as an entry `{vtable, words}`; a plain
//! text's vtable has the words getter (title+0x3756770) at slot 1. With the
//! text tables' lock held (title+0xAB444B8, taken by title+0x4B40 and given
//! back by title+0x4D9DAB0, as the title's own `DOES_TEXT_LABEL_EXIST` at
//! title+0x1CD5270 does), the entry of a label is found by
//! title+0x37580D0 (`find(&selector, label, true, null)`, selector
//! 0xFFFFFFFF00000000 for any table), and its words pointer is set to ours
//! in one aligned store. Nothing is hooked. A table loaded again (a language
//! change) brings the game's words back, so they are put back once a second.
//!
//! Found by VISE (letilav0/VISE, MIT, `core/src/text_labels.cpp`, profile
//! `1.0.2.1`); the addresses here are resolved for the same image and
//! compared before use. No code is taken from it.

use std::collections::HashMap;
use std::ffi::CString;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const EXISTS: usize = 0x1CD_5270;
const EXISTS_ENTRY: [u8; 10] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x3D];
const TEXT_LOCK: usize = 0xAB4_44B8;
const LOCK: usize = 0x4B40;
const LOCK_ENTRY: [u8; 16] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x8B, 0x69, 0x1C, 0x48];
const UNLOCK: usize = 0x4D9_DAB0;
const UNLOCK_ENTRY: [u8; 8] = [0x48, 0x8B, 0x01, 0xFF, 0x49, 0x10, 0x75, 0x2A];
const FIND: usize = 0x375_80D0;
const FIND_ENTRY: [u8; 22] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x78, 0xC5, 0xF9, 0x7F, 0x74, 0x24, 0x60,
];
const GET_WORDS: usize = 0x375_6770;
const GET_WORDS_ENTRY: [u8; 8] = [0x48, 0x8B, 0x41, 0x08, 0xC5, 0xF8, 0x57, 0xC0];
const ANY_TABLE: u64 = 0xFFFF_FFFF_0000_0000;

/// Longest words, in bytes.
pub const MOST_BYTES: usize = 255;
/// Labels with other words at once, by all resources.
const MOST_LABELS: usize = 128;
/// Bytes of words ever kept (they are never freed: an entry may still point
/// at them).
const MOST_KEPT: usize = 256 * 1024;
const KEEP_EVERY: Duration = Duration::from_secs(1);

struct Slot {
    owner: String,
    ours: usize,
    original: usize,
}

#[derive(Default)]
struct State {
    checked: Option<Result<usize, String>>,
    slots: HashMap<u32, Slot>,
    /// Words kept, by their text: one copy each, for the process.
    kept: HashMap<String, usize>,
    kept_bytes: usize,
    kept_at: Option<Instant>,
    /// Labels of our own, by their words.
    labels: HashMap<String, u32>,
    next_label: usize,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static OFF: AtomicBool = AtomicBool::new(false);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// The title's base, once its code is as expected.
fn base(s: &mut State) -> Result<usize, String> {
    s.checked
        .get_or_insert_with(|| {
            let base = crate::pool::title().ok_or("not the build of the game this is for")?;
            let same = |rva: usize, want: &[u8]| {
                let mut now = vec![0u8; want.len()];
                crate::pool::copy(base + rva, &mut now) && now == want
            };
            for (what, rva, want) in [
                ("DOES_TEXT_LABEL_EXIST", EXISTS, &EXISTS_ENTRY[..]),
                ("lock", LOCK, &LOCK_ENTRY[..]),
                ("unlock", UNLOCK, &UNLOCK_ENTRY[..]),
                ("find", FIND, &FIND_ENTRY[..]),
                ("words", GET_WORDS, &GET_WORDS_ENTRY[..]),
            ] {
                if !same(rva, want) {
                    return Err(format!("the title's {what} is not as expected"));
                }
            }
            Ok(base)
        })
        .clone()
}

/// The entry of `label`, if it is a plain text; with the lock held.
///
/// # Safety
/// The text lock is held; `base` is the checked title.
unsafe fn entry(base: usize, label: u32) -> Option<usize> {
    let find: extern "system" fn(*mut u64, u32, bool, usize) -> usize = unsafe { std::mem::transmute(base + FIND) };
    let mut selector = ANY_TABLE;
    let e = find(&mut selector, label, true, 0);
    if e == 0 || !crate::pool::readable(e, 16) {
        return None;
    }
    let vtable = unsafe { *(e as *const usize) };
    // A plain text of the title's, or one of ours.
    let ours = VTABLE.load(Ordering::Acquire);
    (vtable != 0
        && (vtable == ours
            || crate::pool::readable(vtable + 8, 8) && unsafe { *((vtable + 8) as *const usize) } == base + GET_WORDS))
        .then_some(e)
}

/// `work` with the title's text lock held.
fn locked<R>(base: usize, work: impl FnOnce() -> R) -> R {
    let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(base + LOCK) };
    let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(base + UNLOCK) };
    lock(base + TEXT_LOCK);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    unlock(base + TEXT_LOCK);
    r.unwrap_or_else(|p| std::panic::resume_unwind(p))
}

fn words_of(e: usize) -> usize {
    // SAFETY: an entry found with the lock held, 16 bytes readable.
    unsafe { ((e + 8) as *const usize).read_volatile() }
}

fn put(e: usize, words: usize) {
    // SAFETY: as above; one aligned store, so a reader sees old or new words.
    unsafe { ((e + 8) as *mut usize).write_volatile(words) };
}

/// Words fit for a text: 1 to [`MOST_BYTES`] bytes of UTF-8, no control
/// characters.
pub fn fit(words: &str) -> Result<(), String> {
    if words.is_empty() || words.len() > MOST_BYTES {
        return Err(format!("words: 1 to {MOST_BYTES} bytes"));
    }
    if words.chars().any(char::is_control) {
        return Err("words: no control characters".into());
    }
    Ok(())
}

fn keep(s: &mut State, words: &str) -> Result<usize, String> {
    if let Some(&at) = s.kept.get(words) {
        return Ok(at);
    }
    if s.kept_bytes + words.len() + 1 > MOST_KEPT {
        return Err("no room for more words".into());
    }
    let c = CString::new(words).map_err(|_| "words: no NUL".to_owned())?;
    // Never freed: an entry of the title's may point at it after we unload.
    let at = c.into_raw() as usize;
    s.kept_bytes += words.len() + 1;
    s.kept.insert(words.to_owned(), at);
    Ok(at)
}

/// `owner` gives `label` the words `words`: whether the label is a loaded text.
pub fn set(owner: &str, label: u32, words: &str) -> Result<bool, String> {
    if OFF.load(Ordering::Acquire) {
        return Err("texts are off".into());
    }
    fit(words)?;
    with(|s| {
        let base = base(s)?;
        if let Some(slot) = s.slots.get(&label)
            && slot.owner != owner
        {
            return Err(format!("label {label:08x} is {}'s", slot.owner));
        }
        if !s.slots.contains_key(&label) && s.slots.len() >= MOST_LABELS {
            return Err(format!("at most {MOST_LABELS} labels"));
        }
        let ours = keep(s, words)?;
        let before = s.slots.get(&label).map(|slot| (slot.ours, slot.original));
        let found = locked(base, || {
            // SAFETY: the lock is held, the title checked.
            let e = unsafe { entry(base, label) }?;
            let now = words_of(e);
            // Words of ours still there: the game's own are the ones kept.
            let original = match before {
                Some((o, orig)) if now == o => orig,
                _ => now,
            };
            put(e, ours);
            Some(original)
        });
        match found {
            Some(original) => {
                s.slots.insert(label, Slot { owner: owner.to_owned(), ours, original });
                Ok(true)
            }
            None => {
                s.slots.remove(&label);
                Ok(false)
            }
        }
    })
}

/// The game's words back for `label`, if `owner` changed them.
pub fn clear(owner: &str, label: u32) -> bool {
    with(|s| {
        let Some(slot) = s.slots.get(&label).filter(|slot| slot.owner == owner) else { return false };
        let (ours, original) = (slot.ours, slot.original);
        s.slots.remove(&label);
        if let Ok(base) = base(s) {
            locked(base, || {
                // SAFETY: the lock is held, the title checked.
                if let Some(e) = unsafe { entry(base, label) }
                    && words_of(e) == ours
                {
                    put(e, original);
                }
            });
        }
        true
    })
}

/// What a stopped resource changed goes back.
pub fn release(owner: &str) {
    let labels: Vec<u32> = with(|s| s.slots.iter().filter(|(_, v)| v.owner == owner).map(|(k, _)| *k).collect());
    for label in labels {
        clear(owner, label);
    }
}

/// Every label back (before the mod unloads: our words stay in memory, but
/// nothing should keep showing them).
pub fn stop() {
    let all: Vec<(u32, String)> = with(|s| s.slots.iter().map(|(k, v)| (*k, v.owner.clone())).collect());
    for (label, owner) in all {
        clear(&owner, label);
    }
    unhook_find();
}

/// Once a second: words a reloaded table took away are put back.
pub fn tick() {
    with(|s| {
        if s.slots.is_empty() || s.kept_at.is_some_and(|at| at.elapsed() < KEEP_EVERY) {
            return;
        }
        s.kept_at = Some(Instant::now());
        let Ok(base) = base(s) else { return };
        let mut gone = Vec::new();
        locked(base, || {
            for (label, slot) in s.slots.iter_mut() {
                // SAFETY: the lock is held, the title checked.
                match unsafe { entry(base, *label) } {
                    None => gone.push(*label),
                    Some(e) => {
                        let now = words_of(e);
                        if now != slot.ours {
                            slot.original = now;
                            put(e, slot.ours);
                        }
                    }
                }
            }
        });
        for label in gone {
            s.slots.remove(&label);
        }
    });
}

/// The words the game shows for `label` now (ours, if set).
pub fn get(label: u32) -> Option<String> {
    with(|s| {
        let base = base(s).ok()?;
        locked(base, || {
            // SAFETY: the lock is held, the title checked.
            let e = unsafe { entry(base, label) }?;
            let w = words_of(e);
            if w == 0 || !crate::pool::readable(w, 1) {
                return None;
            }
            let mut bytes = Vec::new();
            for i in 0..=MOST_BYTES * 4 {
                if !crate::pool::readable(w + i, 1) {
                    return None;
                }
                // SAFETY: checked readable.
                let b = unsafe { *((w + i) as *const u8) };
                if b == 0 {
                    return Some(String::from_utf8_lossy(&bytes).into_owned());
                }
                bytes.push(b);
            }
            None
        })
    })
}

/// A label as a resource names it: 8 hex digits (0x optional), or a label
/// name, hashed as the game does (joaat of the lower case).
pub fn parse_label(text: &str) -> Option<u32> {
    let t = text.trim();
    if t.is_empty() || t.len() > 96 {
        return None;
    }
    let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"));
    if let Some(h) = hex {
        return u32::from_str_radix(h, 16).ok().filter(|&v| v != 0);
    }
    if t.len() == 8 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        return u32::from_str_radix(t, 16).ok().filter(|&v| v != 0);
    }
    t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_').then(|| joaat(t))
}

pub fn joaat(text: &str) -> u32 {
    let mut h: u32 = 0;
    for b in text.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}


// ---- labels of our own ------------------------------------------------
//
// The title's text lookup (`find`, title+0x37580D0) is hooked at its entry:
// a hash in our range ("SXM" + 1 ..) that a resource asked for is answered
// with an entry of ours, `{vtable, words}`, before the title looks. The
// vtable's code and the entries live in memory that is never freed, so a
// text the title still holds after the mod unloads stays readable. A hash
// the title has a text under is never used.

const OURS_FIRST: u32 = 0x5358_4D01;
const OURS_MOST: usize = 256;
/// What the lookup tells its caller about the table an entry of ours is in.
const OURS_TABLE: u64 = 0xFFFF_FFFE_A5B6_7FD4;
static OUR_HASH: [AtomicU32; OURS_MOST] = [const { AtomicU32::new(0) }; OURS_MOST];
static OUR_ENTRY: [AtomicUsize; OURS_MOST] = [const { AtomicUsize::new(0) }; OURS_MOST];
static FIND_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static FIND_UNDO: Mutex<Option<crate::entry_hook::Hooked>> = Mutex::new(None);
static VTABLE: AtomicUsize = AtomicUsize::new(0);

const FIND_HOOK: crate::entry_hook::Entry =
    crate::entry_hook::Entry { what: "text find", rva: FIND, bytes: &FIND_ENTRY, moved: 16 };

/// `get(self, _, record)`: the words to record+0x18, true; `false` without.
pub(crate) const GET_CODE: [u8; 19] = [
    0x48, 0x8B, 0x41, 0x08, // mov rax, [rcx+8]
    0x48, 0x85, 0xC0, // test rax, rax
    0x74, 0x07, // jz none
    0x49, 0x89, 0x40, 0x18, // mov [r8+18h], rax
    0xB0, 0x01, // mov al, 1
    0xC3, // ret
    0x31, 0xC0, // none: xor eax, eax
    0xC3,
];
const OTHER_CODE: [u8; 3] = [0x31, 0xC0, 0xC3];

/// Research: labels the game looked up (`gametext asked`).
static ASKED: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
static ASK_LOG: AtomicBool = AtomicBool::new(false);

fn asked(hash: u32) {
    if !ASK_LOG.load(Ordering::Relaxed) || hash == 0 {
        return;
    }
    for slot in &ASKED {
        match slot.compare_exchange(0, hash, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(h) if h == hash => return,
            Err(_) => {}
        }
    }
}

extern "system" fn on_find(table: usize, hash: u32, exact: u8, found: usize) -> usize {
    asked(hash);
    let i = hash.wrapping_sub(OURS_FIRST) as usize;
    if i < OURS_MOST && OUR_HASH[i].load(Ordering::Acquire) == hash {
        let e = OUR_ENTRY[i].load(Ordering::Acquire);
        if e != 0 {
            for at in [table, found] {
                if at != 0 {
                    // SAFETY: the caller's out slot for the table.
                    unsafe { (at as *mut u64).write_unaligned(OURS_TABLE) };
                }
            }
            return e;
        }
    }
    // SAFETY: set before the entry was changed.
    let go: extern "system" fn(usize, u32, u8, usize) -> usize =
        unsafe { std::mem::transmute(FIND_TRAMPOLINE.load(Ordering::Acquire)) };
    go(table, hash, exact, found)
}

/// The vtable's page (code and table) and the lookup's hook, once.
fn ours_ready(s: &mut State) -> Result<usize, String> {
    let base = base(s)?;
    // The list menus check this entry's bytes once: let them see it
    // unpatched, or race and resource menus stay off for the session.
    let _ = crate::list_menu::supported();
    if VTABLE.load(Ordering::Acquire) != 0 {
        return Ok(base);
    }
    let page = crate::entry_hook::page().ok_or("no memory for texts")?;
    let (get, other, table) = (page, page + 32, page + 64);
    // SAFETY: our own fresh page, never freed.
    unsafe {
        std::ptr::copy_nonoverlapping(GET_CODE.as_ptr(), get as *mut u8, GET_CODE.len());
        std::ptr::copy_nonoverlapping(OTHER_CODE.as_ptr(), other as *mut u8, OTHER_CODE.len());
        for slot in 0..6 {
            ((table + slot * 8) as *mut usize).write(if slot == 1 { get } else { other });
        }
    }
    crate::entry_hook::flush(page, 64);
    let ready = crate::entry_hook::prepare(base, &[(&FIND_HOOK, on_find as *const () as usize)])?;
    FIND_TRAMPOLINE.store(ready.trampolines[0], Ordering::Release);
    let hooked = crate::entry_hook::commit(ready)?;
    *FIND_UNDO.lock().unwrap_or_else(|e| e.into_inner()) = Some(hooked);
    VTABLE.store(table, Ordering::Release);
    Ok(base)
}

/// A label of our own with `words`: the same words, the same label. It
/// keeps its words for the session.
pub fn label(words: &str) -> Result<u32, String> {
    if OFF.load(Ordering::Acquire) {
        return Err("texts are off".into());
    }
    fit(words)?;
    with(|s| {
        if let Some(&h) = s.labels.get(words) {
            return Ok(h);
        }
        let base = ours_ready(s)?;
        let vtable = VTABLE.load(Ordering::Acquire);
        while s.next_label < OURS_MOST {
            let i = s.next_label;
            s.next_label += 1;
            let hash = OURS_FIRST + i as u32;
            // Not served yet, so this asks the title alone.
            let taken = locked(base, || {
                // SAFETY: the title's lookup (checked), with its lock held.
                let find: extern "system" fn(*mut u64, u32, bool, usize) -> usize =
                    unsafe { std::mem::transmute(base + FIND) };
                let mut selector = ANY_TABLE;
                find(&mut selector, hash, true, 0) != 0
            });
            if taken {
                continue;
            }
            let words_at = keep(s, words)?;
            let entry = Box::leak(Box::new([vtable, words_at])) as *mut [usize; 2] as usize;
            OUR_ENTRY[i].store(entry, Ordering::Release);
            OUR_HASH[i].store(hash, Ordering::Release);
            s.labels.insert(words.to_owned(), hash);
            return Ok(hash);
        }
        Err(format!("at most {OURS_MOST} labels of our own"))
    })
}

/// The lookup as it was (before the mod unloads); our entries stay.
fn unhook_find() {
    if let Some(h) = FIND_UNDO.lock().unwrap_or_else(|e| e.into_inner()).take() {
        crate::entry_hook::restore(&h);
    }
}

/// `mod sixm gametext get|set|clear <label> [words]`.
pub fn command(args: &[&str]) -> Result<String, String> {
    match args {
        ["get", label] => {
            let l = parse_label(label).ok_or("label: 8 hex digits or a name")?;
            Ok(match get(l) {
                Some(w) => format!("text {l:08x}: {w}"),
                None => format!("text {l:08x}: not a loaded text"),
            })
        }
        ["set", label, words @ ..] if !words.is_empty() => {
            let l = parse_label(label).ok_or("label: 8 hex digits or a name")?;
            let words = words.join(" ");
            Ok(if set("console", l, &words)? { format!("text {l:08x} set") } else { format!("text {l:08x}: not a loaded text") })
        }
        ["clear", label] => {
            let l = parse_label(label).ok_or("label: 8 hex digits or a name")?;
            Ok(if clear("console", l) { format!("text {l:08x}: the game's words again") } else { format!("text {l:08x}: not set by the console") })
        }
        ["asked", "on"] => {
            with(|s| ours_ready(s).map(|_| ()))?;
            for s in &ASKED {
                s.store(0, Ordering::Release);
            }
            ASK_LOG.store(true, Ordering::Release);
            Ok("game text: labels the game looks up are kept (asked list)".into())
        }
        ["asked", "off"] => {
            ASK_LOG.store(false, Ordering::Release);
            Ok("game text: labels no longer kept".into())
        }
        ["asked", "list"] => {
            let hashes: Vec<u32> = ASKED.iter().map(|s| s.load(Ordering::Acquire)).filter(|&h| h != 0).collect();
            let words: Vec<String> = hashes.iter().map(|&h| format!("{h:08x}={}", get(h).unwrap_or_else(|| "?".into()))).collect();
            Ok(format!("game text: {} labels asked: {}", hashes.len(), words.join(" | ")))
        }
        [] | ["status"] => Ok(with(|s| {
            format!(
                "game text: {} | {} labels set | {} bytes kept",
                match base(s) { Ok(_) => "ready".to_owned(), Err(e) => e },
                s.slots.len(),
                s.kept_bytes
            )
        })),
        _ => Err("gametext [status|get <label>|set <label> <words>|clear <label>|asked on|off|list]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_hex_or_names() {
        assert_eq!(parse_label("0x3E223E66"), Some(0x3E22_3E66));
        assert_eq!(parse_label("3e223e66"), Some(0x3E22_3E66));
        assert_eq!(parse_label("0x0"), None);
        assert_eq!(parse_label(""), None);
        assert_eq!(parse_label("has space"), None);
        assert_eq!(parse_label("INPUT_PHONE"), Some(joaat("input_phone")));
    }

    #[test]
    fn joaat_is_the_games() {
        // Known: joaat("adder") = 0xB779A091.
        assert_eq!(joaat("adder"), 0xB779_A091);
        assert_eq!(joaat("ADDER"), 0xB779_A091);
    }

    #[test]
    fn words_must_fit() {
        assert!(fit("Taxi").is_ok());
        assert!(fit("Ünïcödé €").is_ok());
        assert!(fit("").is_err());
        assert!(fit(&"x".repeat(256)).is_err());
        assert!(fit("a\nb").is_err());
    }

    #[test]
    fn words_are_kept_once() {
        let mut s = State::default();
        let a = keep(&mut s, "Ober").unwrap();
        let b = keep(&mut s, "Ober").unwrap();
        assert_eq!(a, b);
        assert_eq!(s.kept_bytes, 5);
    }
}
