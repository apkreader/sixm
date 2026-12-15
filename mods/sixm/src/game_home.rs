//! The game phone's home screen as the title's scripts build it, and tiles
//! of resources in it: their own apps, and stock apps they hide.
//!
//! The phone's script hands its data to the UI through five natives: an
//! object registered by name (title+0x44CCEE0) and let go (title+0x44CE460),
//! a field it changed (title+0x44CC9A0), a list it cleared (title+0x44CC860)
//! and a text it made (title+0x37589B0). The home screen is the object named
//! 0x5AF9E133 of class 0x910D6A0F; its grid (home+0x28) is cleared before the
//! script fills it, and the "N Notifications" text (one of three hashes)
//! closes the fill. Only there, on the script's thread and right after the
//! title's own code, are tiles taken out and added: a new tile is a wrapper
//! and an item made by the VM's own `new` (title+0x7CD470), stored by its
//! array store (title+0x3DFDBB0, which keeps the collector's barrier), told
//! to the UI field by field (title+0x1517F10) and as appended
//! (title+0x44D1310); a hidden one is moved out and told as removed
//! (title+0x5E526E0). Those calls take the scripts' UI lock (title+0xAAD44E0).
//!
//! A tile's launch reaches its resource as `taken` (`game_phone`): its id
//! is taken for it, so the script never sees an app it does not know.
//!
//! Found by VISE (letilav0/VISE, MIT, `core/src/game_ui.cpp`, profile
//! `1.0.2.1`); the addresses are resolved for the same image and its bytes
//! compared before anything is changed. No code is taken from it.

use crate::entry_hook::{self, Entry, Hooked};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

const HOME_NAME: u32 = 0x5AF9_E133;
const HOME_CLASS: u32 = 0x910D_6A0F;
const CONTACTS_NAME: u32 = 0xC863_AC9E;
const CONTACTS_CLASS: u32 = 0x3EE8_D224;
const WRAPPER_CLASS: u32 = 0x3300_F2B0;
const ITEM_CLASS: u32 = 0x5E56_4F80;
const CARD_COUNTS: [u32; 3] = [0xCC80_8DDD, 0xB779_D600, 0xA785_3678];

/// Offsets from the home's fields (object + 8).
pub(crate) const FIELD_GRID: usize = 0x28;
/// Grid list and its array, from the object start.
const LIST_STORAGE: usize = 0x8;
const LIST_COUNT: usize = 0x10;
const LIST_CHANGES: usize = 0x14;
const ARRAY_LENGTH: usize = 0x8;
const ARRAY_ROOM: usize = 0xC;
const ARRAY_ELEMENTS: usize = 0x28;
const WRAPPER_ITEM: usize = 0x8;
const WRAPPER_WORD: usize = 0x10;
/// A grid item's fields (from item + 8).
const ITEM_ID: usize = 0x0;
const ITEM_LABEL: usize = 0x4;
const ITEM_ICON: usize = 0x8;
const ITEM_DOT: usize = 0x10;
const ITEM_ENABLED: usize = 0x11;
const ITEM_PULSE: usize = 0x12;
const ITEM_FIELDS: usize = 0x20;
const MOST_TILES: u32 = 64;
/// Own apps and hidden stock apps, by all resources.
pub const MOST_APPS: usize = 12;
const MOST_HIDDEN: usize = 16;

/// The scripts' UI command lock and its functions (the text lock's, checked
/// in `game_text`).
const UI_LOCK: usize = 0xAAD_44E0;
const LOCK: usize = 0x4B40;
const UNLOCK: usize = 0x4D9_DAB0;

/// The VM's functions used to change the grid, compared before first use.
const NEW: (usize, &[u8]) = (0x7C_D470, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x5C, 0x24, 0x28, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xD7]);
const STORE: (usize, &[u8]) = (0x3DF_DBB0, &[0x4C, 0x8B, 0x49, 0x20, 0x48, 0x89, 0xC8, 0x45, 0x8B, 0x51, 0x6C, 0x41, 0xF6, 0xC2, 0x1C, 0x74, 0x50]);
const NOTIFY_FIELD: (usize, &[u8]) = (0x151_7F10, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCE, 0xE8]);
const NOTIFY_APPENDED: (usize, &[u8]) = (0x44D_1310, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60, 0x48, 0x8D, 0x54, 0x24, 0x20, 0x48, 0xC7, 0x02, 0, 0, 0, 0, 0xE8]);
const NOTIFY_REMOVED: (usize, &[u8]) = (0x5E5_26E0, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x68, 0x89, 0xD6, 0x48, 0x8D, 0x54, 0x24, 0x28, 0x48, 0xC7, 0x02, 0, 0, 0, 0]);

const REGISTER: usize = 0;
const UNREGISTER: usize = 1;
const FIELD: usize = 2;
const CLEARED: usize = 3;
const TEXT: usize = 4;
const TYPE: usize = 5;
const TYPE_FIELD: usize = 6;

const HOOKS: [Entry; 7] = [
    Entry { what: "register", rva: 0x44C_CEE0, bytes: &[0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x0F, 0x88], moved: 5 },
    Entry { what: "unregister", rva: 0x44C_E460, bytes: &[0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x7F], moved: 5 },
    Entry { what: "field", rva: 0x44C_C9A0, bytes: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x28], moved: 6 },
    Entry { what: "cleared", rva: 0x44C_C860, bytes: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x28], moved: 6 },
    Entry { what: "text", rva: 0x375_89B0, bytes: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x44], moved: 7 },
    Entry { what: "register type", rva: 0x44C_D140, bytes: &[0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x0F, 0x88, 0x8C, 0, 0, 0], moved: 5 },
    Entry { what: "register type field", rva: 0x44C_D080, bytes: &[0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x0F, 0x88, 0x8D, 0, 0, 0], moved: 5 },
];

static TRAMPOLINES: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];
static HOOKED: AtomicBool = AtomicBool::new(false);
static TRIED: AtomicBool = AtomicBool::new(false);
static UNDO: Mutex<Option<Hooked>> = Mutex::new(None);
/// Whether the VM's functions checked out; tiles change only then.
static WRITABLE: AtomicBool = AtomicBool::new(false);
/// The home's fields (object + 8), 0 when none is registered.
static HOME: AtomicUsize = AtomicUsize::new(0);
static CONTACTS: AtomicUsize = AtomicUsize::new(0);
static FILLING: AtomicBool = AtomicBool::new(false);
static FILLS: AtomicU64 = AtomicU64::new(0);
static CALLS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
/// Whether new objects, types and fields go to the log as they come.
static INVENTORY_LOG: AtomicBool = AtomicBool::new(false);
/// Research writes, done on the script's thread at its next field notify.
static POKES: Mutex<Vec<(usize, u32, bool)>> = Mutex::new(Vec::new());

fn pokes_run() {
    let list = std::mem::take(&mut *POKES.lock().unwrap_or_else(|e| e.into_inner()));
    for (at, v, wide) in list {
        if !crate::pool::readable(at, 4) {
            note(format!("game ui: poke {at:#x} not readable any more"));
            continue;
        }
        if wide {
            put32(at, v);
        } else {
            // SAFETY: a readable byte of a script object (research).
            unsafe { *(at as *mut u8) = v as u8 };
        }
        let ok = notify_field(at);
        note(format!("game ui: poked {at:#x} = {v:#x}, notify {}", if ok { "ok" } else { "faulted" }));
    }
}

/// Research: every field the scripts notify, with its value, to the log.
static FIELD_LOG: AtomicBool = AtomicBool::new(false);
/// Research: an object to walk (its name), where it was registered and how
/// many field notifies until it is walked again.
static DEEP: Mutex<Option<(u32, usize, u32, u32)>> = Mutex::new(None);

/// A tile of the home grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub id: u32,
    pub label: u32,
    pub icon: u64,
    pub dot: bool,
    pub enabled: bool,
}

/// An app of a resource's in the grid.
#[derive(Clone, Debug)]
struct App {
    owner: String,
    name: String,
    id: u32,
    label: u32,
    /// The stock app whose icon it shows (0: the grid's last icon).
    icon_of: u32,
    dot: bool,
    /// The stock app whose screen it opens (0: none, a launch is `taken`).
    borrow: u32,
    /// Texts set while its borrowed screen is open: (label, words).
    texts: Vec<(u32, String)>,
    /// Its own picture (a key in the game's store; 0: `icon_of`'s icon).
    icon_key: u64,
    /// Extra rows its borrowed Settings screen shows (0 to 2).
    rows: u8,
    /// The rows of its list page (Settings row 1), and their labels.
    list: Vec<String>,
    /// Two labels per row (row i: 2i and 2i+1). Each new list takes the
    /// other set: the UI draws an item again only when its label changes.
    list_labels: Vec<u32>,
    list_bank: usize,
}

#[derive(Default)]
struct Seen {
    /// Lines for the mod's log, written by the next tick.
    lines: Vec<String>,
    /// The grid as the last fill left it.
    grid: Vec<Tile>,
    /// Stock tiles of the last fill, before any was hidden.
    stock: Vec<Tile>,
    /// Home fields the script changed, by offset: how often.
    fields: Vec<(usize, u32)>,
    /// Every object, type and field the scripts registered (research).
    inventory: Vec<String>,
    inventory_seen: std::collections::HashSet<String>,
    /// The last object registered under each name.
    objects: Vec<(u32, u32, usize)>,
    apps: Vec<App>,
    hidden: Vec<(String, u32)>,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Seen) -> R) -> R {
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Seen::default))
}

pub(crate) fn note(line: String) {
    with(|s| {
        if s.lines.len() < 64 {
            s.lines.push(line);
        }
    });
}

fn word(at: usize) -> Option<usize> {
    (at >= 0x10000 && crate::pool::readable(at, 8))
        // SAFETY: checked readable.
        .then(|| unsafe { (at as *const usize).read_unaligned() })
}

fn word32(at: usize) -> Option<u32> {
    (at >= 0x10000 && crate::pool::readable(at, 4))
        // SAFETY: checked readable.
        .then(|| unsafe { (at as *const u32).read_unaligned() })
}

fn byte(at: usize) -> Option<u8> {
    (at >= 0x10000 && crate::pool::readable(at, 1))
        // SAFETY: checked readable.
        .then(|| unsafe { *(at as *const u8) })
}

/// The class hash of a VM object (its class at +0, the hash at class+0x18).
fn class_of(object: usize) -> Option<u32> {
    word(object).filter(|&c| c != 0).and_then(|c| word32(c + 0x18))
}

/// The first `N` arguments of a native call (`*cell` is their array).
fn args<const N: usize>(cell: usize) -> Option<[u64; N]> {
    let array = word(cell).filter(|&a| a != 0)?;
    let mut out = [0u64; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = word(array + i * 8)? as u64;
    }
    Some(out)
}

/// The grid's list and array as they are now.
#[derive(Clone, Copy, Debug)]
struct Grid {
    list: usize,
    storage: usize,
    count: u32,
    changes: u32,
    room: u32,
    length: u32,
}

fn grid_of(home: usize) -> Result<Grid, String> {
    let list = word(home + FIELD_GRID).filter(|&l| l != 0).ok_or("no grid list")?;
    let storage = word(list + LIST_STORAGE).filter(|&s| s != 0).ok_or("no grid storage")?;
    let g = Grid {
        list,
        storage,
        count: word32(list + LIST_COUNT).ok_or("grid count unreadable")?,
        changes: word32(list + LIST_CHANGES).ok_or("grid changes unreadable")?,
        room: word32(storage + ARRAY_ROOM).ok_or("grid room unreadable")?,
        length: word32(storage + ARRAY_LENGTH).ok_or("grid length unreadable")?,
    };
    if g.count > g.room || g.room > MOST_TILES || g.length < g.count || g.length > MOST_TILES {
        return Err(format!("grid out of bounds: count {} room {} length {}", g.count, g.room, g.length));
    }
    Ok(g)
}

fn element(g: &Grid, i: u32) -> Option<usize> {
    word(g.storage + ARRAY_ELEMENTS + i as usize * 8)
}

/// The wrapper at `i` and its item, if both are what a tile is.
fn tile_at(g: &Grid, i: u32) -> Option<(usize, usize)> {
    let wrapper = element(g, i).filter(|&w| w != 0)?;
    if class_of(wrapper) != Some(WRAPPER_CLASS) {
        return None;
    }
    let item = word(wrapper + WRAPPER_ITEM).filter(|&w| w != 0)?;
    (class_of(item) == Some(ITEM_CLASS)).then_some((wrapper, item))
}

fn read_tile(item: usize) -> Option<Tile> {
    let f = item + 8;
    Some(Tile {
        id: word32(f + ITEM_ID)?,
        label: word32(f + ITEM_LABEL)?,
        icon: word(f + ITEM_ICON)? as u64,
        dot: byte(f + ITEM_DOT)? != 0,
        enabled: byte(f + ITEM_ENABLED)? != 0,
    })
}

/// The tiles of the grid at `home` + 0x28.
pub(crate) fn read_grid(home: usize) -> Result<Vec<Tile>, String> {
    let g = grid_of(home)?;
    (0..g.count)
        .map(|i| tile_at(&g, i).and_then(|(_, item)| read_tile(item)).ok_or(format!("tile {i}: not a tile")))
        .collect()
}

/// The registered home's fields (object + 8), if any.
pub fn home() -> Option<usize> {
    Some(HOME.load(Ordering::Acquire)).filter(|&h| h != 0)
}

/// Whether the script is between the grid's clear and its "N Notifications".
pub fn filling() -> bool {
    FILLING.load(Ordering::Acquire)
}

/// `work(base)` with the scripts' UI lock held.
pub(crate) fn ui_locked<R>(work: impl FnOnce(usize) -> R) -> Option<R> {
    let base = crate::pool::title()?;
    // SAFETY: lock and unlock are the title's, compared by `game_text`;
    // the lock object is the UI's.
    let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(base + LOCK) };
    let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(base + UNLOCK) };
    lock(base + UI_LOCK);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(base)));
    unlock(base + UI_LOCK);
    r.ok()
}

// ---- the VM's own functions -------------------------------------------

fn vm_new(base: usize, class: usize) -> Option<usize> {
    // SAFETY: the title's `new` (compared), on the script's thread inside one
    // of its natives: `(out, class)`.
    let new: extern "system" fn(*mut usize, usize) = unsafe { std::mem::transmute(base + NEW.0) };
    let mut out = 0usize;
    new(&mut out, class);
    (out != 0).then_some(out)
}

fn vm_store(base: usize, array: usize, index: u32, value: usize) {
    // SAFETY: the title's array store (compared): `(array, index, value)`.
    let store: extern "system" fn(usize, u32, usize) = unsafe { std::mem::transmute(base + STORE.0) };
    store(array, index, value);
}

fn notify_field(field: usize) -> bool {
    ui_locked(|base| {
        // SAFETY: the title's field notify (compared): `(field)`.
        let f: extern "system" fn(usize) = unsafe { std::mem::transmute(base + NOTIFY_FIELD.0) };
        f(field);
    })
    .is_some()
}

fn notify_appended(field: usize) -> bool {
    ui_locked(|base| {
        // SAFETY: the title's list-appended notify (compared): `(field)`.
        let f: extern "system" fn(usize) = unsafe { std::mem::transmute(base + NOTIFY_APPENDED.0) };
        f(field);
    })
    .is_some()
}

fn notify_removed(field: usize, index: u32) -> bool {
    ui_locked(|base| {
        // SAFETY: the title's list-removed notify (compared): `(field, index)`.
        let f: extern "system" fn(usize, u32) = unsafe { std::mem::transmute(base + NOTIFY_REMOVED.0) };
        f(field, index);
    })
    .is_some()
}

fn put32(at: usize, v: u32) {
    // SAFETY: a field of a VM object read just before.
    unsafe { (at as *mut u32).write_unaligned(v) }
}

fn put64(at: usize, v: usize) {
    // SAFETY: as above.
    unsafe { (at as *mut usize).write_unaligned(v) }
}

// ---- changing the grid (inside the fill, on the script's thread) --------

/// Takes the tile at `i` out of the grid: the ones after it move up.
fn remove_at(base: usize, home: usize, i: u32) -> Result<(), String> {
    let g = grid_of(home)?;
    if i >= g.count {
        return Err("no such tile".into());
    }
    for j in i..g.count - 1 {
        let next = element(&g, j + 1).ok_or("tile unreadable")?;
        vm_store(base, g.storage, j, next);
    }
    vm_store(base, g.storage, g.count - 1, 0);
    put32(g.list + LIST_COUNT, g.count - 1);
    put32(g.list + LIST_CHANGES, g.changes.wrapping_add(1));
    if !notify_removed(home + FIELD_GRID, i) {
        return Err("removed notify faulted".into());
    }
    Ok(())
}

/// The tile a new one copies: the last with an icon (a plain wrapper class,
/// so `new` makes the wrapper young as the item will be). Its wrapper class,
/// item class, item and wrapper word.
fn template(g: &Grid) -> Option<(usize, usize, usize, usize)> {
    let mut found = None;
    for i in (0..g.count).rev() {
        let Some((wrapper, item)) = tile_at(g, i) else { continue };
        let Some(wclass) = word(wrapper) else { continue };
        if word32(wclass + 0x6C).is_none_or(|f| f & 0x405C != 0) {
            continue;
        }
        let (Some(iclass), Some(w)) = (word(item), word(wrapper + WRAPPER_WORD)) else { continue };
        let with_icon = word(item + 8 + ITEM_ICON).is_some_and(|k| k != 0);
        if found.is_none() || with_icon {
            found = Some((wclass, iclass, item, w));
        }
        if with_icon {
            break;
        }
    }
    found
}

/// Appends one tile: `(id, label, icon)`.
fn append(base: usize, home: usize, id: u32, label: u32, icon: u64, dot: bool) -> Result<(), &'static str> {
    let g = grid_of(home).map_err(|_| "grid read")?;
    if g.count >= g.room {
        return Err("grid full");
    }
    let (wclass, iclass, _, _) = template(&g).ok_or("no tile to copy")?;
    let slot = g.count;
    // The wrapper first, parked past the count: the array keeps it alive and
    // the collector sees it when the item is made.
    let wrapper = vm_new(base, wclass).ok_or("wrapper alloc")?;
    let g = grid_of(home).map_err(|_| "grid reread")?;
    if g.count != slot || slot >= g.room {
        return Err("grid changed");
    }
    vm_store(base, g.storage, slot, wrapper);
    put32(g.storage + ARRAY_LENGTH, g.length.max(slot + 1));
    let item = vm_new(base, iclass).ok_or("item alloc")?;
    // `new` may have moved what the arrays hold: read again.
    let g = grid_of(home).map_err(|_| "grid reread")?;
    if g.count != slot {
        return Err("grid changed");
    }
    let live = element(&g, slot).filter(|&w| w != 0).ok_or("wrapper lost")?;
    let (_, _, model_item, model_word) = template(&g).ok_or("model lost")?;
    let mut fields = [0u8; ITEM_FIELDS];
    if !crate::pool::copy(model_item + 8, &mut fields) {
        return Err("model fields");
    }
    let f = item + 8;
    // SAFETY: the item was just made, ITEM_FIELDS bytes after its class.
    unsafe { std::ptr::copy_nonoverlapping(fields.as_ptr(), f as *mut u8, ITEM_FIELDS) };
    put32(f + ITEM_ID, id);
    put32(f + ITEM_LABEL, label);
    put64(f + ITEM_ICON, icon as usize);
    // SAFETY: as above.
    unsafe {
        *((f + ITEM_DOT) as *mut u8) = dot as u8;
        *((f + ITEM_ENABLED) as *mut u8) = 1;
        *((f + ITEM_PULSE) as *mut u8) = 0;
    }
    put64(live + WRAPPER_ITEM, item);
    put64(live + WRAPPER_WORD, model_word);
    for off in [ITEM_ID, ITEM_ICON, ITEM_DOT, ITEM_LABEL] {
        if !notify_field(f + off) {
            return Err("field notify");
        }
    }
    let g = grid_of(home).map_err(|_| "grid reread")?;
    if g.count != slot {
        return Err("grid changed");
    }
    let landed = tile_at(&g, slot).and_then(|(_, it)| read_tile(it));
    if landed.is_none_or(|t| t.id != id || t.label != label) {
        return Err("item verify");
    }
    put32(g.storage + ARRAY_LENGTH, g.length.max(slot + 1));
    put32(g.list + LIST_COUNT, slot + 1);
    put32(g.list + LIST_CHANGES, g.changes.wrapping_add(1));
    if !notify_appended(home + FIELD_GRID) {
        return Err("append notify");
    }
    Ok(())
}

/// At the fill's end: hidden stock tiles out, the resources' apps in.
fn fill(home: usize, n: u64) {
    let Some(base) = crate::pool::title() else { return };
    let stock = match read_grid(home) {
        Ok(t) => t,
        Err(e) => {
            note(format!("game home: fill {n} ends; grid not read: {e}"));
            return;
        }
    };
    let (apps, hidden) = with(|s| {
        s.stock = stock.clone();
        (s.apps.clone(), s.hidden.iter().map(|h| h.1).collect::<Vec<_>>())
    });
    let mut done = Vec::new();
    if WRITABLE.load(Ordering::Acquire) {
        for id in &hidden {
            let at = read_grid(home).ok().and_then(|t| t.iter().position(|t| t.id == *id));
            if let Some(i) = at {
                match remove_at(base, home, i as u32) {
                    Ok(()) => done.push(format!("-{id:08x}")),
                    Err(e) => {
                        done.push(format!("-{id:08x} failed: {e}"));
                        break;
                    }
                }
            }
        }
        for a in &apps {
            let icon = stock.iter().find(|t| t.id == a.icon_of).map_or(0, |t| t.icon);
            let icon = if icon != 0 { icon } else { stock.iter().rev().find(|t| t.icon != 0).map_or(0, |t| t.icon) };
            let icon = if a.icon_key != 0 && crate::game_picture::ready(a.icon_key) { a.icon_key } else { icon };
            match append(base, home, if a.borrow != 0 { a.borrow } else { a.id }, a.label, icon, a.dot) {
                Ok(()) => done.push(format!("+{:08x} {}", a.id, a.name)),
                Err(e) => {
                    done.push(format!("+{:08x} {} failed: {e}", a.id, a.name));
                    break;
                }
            }
        }
    } else if !apps.is_empty() || !hidden.is_empty() {
        done.push("tiles unchanged: the VM's functions are not as expected".into());
    }
    let now = read_grid(home).unwrap_or_default();
    let room = grid_of(home).map_or(0, |g| g.room);
    note(format!(
        "game home: fill {n} ends with {} tiles (room {room}){}{}",
        now.len(),
        if done.is_empty() { String::new() } else { format!(" | {}", done.join(", ")) },
        if n == 1 { format!(" | {}", describe(&now)) } else { String::new() },
    ));
    mark_borrowed(&now, &apps);
    with(|s| s.grid = now);
}

fn after(which: usize, cell: usize) {
    CALLS[which].fetch_add(1, Ordering::Relaxed);
    match which {
        REGISTER => {
            let Some([name, object]) = args::<2>(cell) else { return };
            let (name, object) = (name as u32, object as usize);
            if object == 0 {
                return;
            }
            let class = class_of(object).unwrap_or(0);
            remember_object(name, class, object);
            deep_registered(name, class, object);
            if INVENTORY_LOG.load(Ordering::Acquire) {
                // Now, while the object is where the script has it: it may
                // move with the next collection.
                note(format!("game ui: object {name:08x} fields {}", dump(object, 0x100)));
                if let Some(klass) = word(object).filter(|&k| k >= 0x10000) {
                    note(format!("game ui: class {class:08x} {}", dump(klass - 8, 0x100)));
                }
            }
            if name == HOME_NAME && class_of(object) == Some(HOME_CLASS) {
                let home = object + 8;
                if HOME.swap(home, Ordering::AcqRel) != home {
                    note(format!("game home: registered at {home:#x}"));
                }
            } else if name == CONTACTS_NAME
                && class_of(object) == Some(CONTACTS_CLASS)
                && CONTACTS.swap(object, Ordering::AcqRel) != object
            {
                note(format!("game home: contacts registered at {object:#x}"));
            }
        }
        UNREGISTER => {
            let Some([object]) = args::<1>(cell) else { return };
            let object = object as usize;
            if object != 0 && object + 8 == HOME.load(Ordering::Acquire) {
                *focus_slot() = None;
                HOME.store(0, Ordering::Release);
                FILLING.store(false, Ordering::Release);
                note("game home: let go".into());
            } else if object != 0 && object == CONTACTS.load(Ordering::Acquire) {
                CONTACTS.store(0, Ordering::Release);
            }
        }
        FIELD => {
            if let Some([field]) = args::<1>(cell) {
                rows_notified(field as usize);
                settings_notified(field as usize);
                if !POKES.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
                    pokes_run();
                }
                deep_later();
                if FIELD_LOG.load(Ordering::Acquire) {
                    let f = field as usize;
                    let w = word(f).unwrap_or(0);
                    note(format!("game ui: notify {f:#x} = {w:016x} {}", ascii_at(w)));
                }
            }
            let (Some(home), Some([field])) = (home(), args::<1>(cell)) else { return };
            if let Some(off) = (field as usize).checked_sub(home).filter(|&o| o < 0x200) {
                keep_focus(home, off);
                with(|s| {
                    if let Some(f) = s.fields.iter_mut().find(|f| f.0 == off) {
                        f.1 = f.1.saturating_add(1);
                    } else if s.fields.len() < 32 {
                        s.fields.push((off, 1));
                    }
                });
            }
        }
        CLEARED => {
            let (Some(home), Some([field])) = (home(), args::<1>(cell)) else { return };
            if field as usize == home + FIELD_GRID {
                FILLING.store(true, Ordering::Release);
            }
        }
        TEXT => {
            if !FILLING.load(Ordering::Acquire) {
                return;
            }
            let Some(a) = args::<3>(cell) else { return };
            if !a.iter().any(|&v| CARD_COUNTS.contains(&(v as u32))) {
                return;
            }
            FILLING.store(false, Ordering::Release);
            let n = FILLS.fetch_add(1, Ordering::AcqRel) + 1;
            if let Some(home) = home() {
                fill(home, n);
            }
        }
        TYPE => {
            let Some([t]) = args::<1>(cell) else { return };
            inventory(format!("type {}", type_name(t as usize)));
        }
        TYPE_FIELD => {
            let Some([key, value, field]) = args::<3>(cell) else { return };
            inventory(format!(
                "field key {:08x} value {} field {}",
                key as u32,
                type_name(value as usize),
                type_name(field as usize)
            ));
        }
        _ => {}
    }
}

// ---- what the scripts build their screens from (research) ---------------

/// A new line of the inventory: kept once, and logged when asked.
fn inventory(line: String) {
    let new = with(|s| {
        if s.inventory.len() >= 20_000 || !s.inventory_seen.insert(line.clone()) {
            return false;
        }
        s.inventory.push(line.clone());
        true
    });
    if new && INVENTORY_LOG.load(Ordering::Acquire) {
        note(format!("game ui: {line}"));
    }
}

fn remember_object(name: u32, class: u32, object: usize) {
    with(|s| {
        if let Some(o) = s.objects.iter_mut().find(|o| o.0 == name) {
            *o = (name, class, object);
        } else if s.objects.len() < 256 {
            s.objects.push((name, class, object));
        }
    });
    inventory(format!("object {name:08x} class {class:08x}"));
}

/// What a registration's argument is: a type object (the class hash it
/// names), an object of a class, or a plain value.
/// Research: what a pointer points at, as printable text (strings show up).
fn ascii_at(v: usize) -> String {
    if v < 0x10000 || !crate::pool::readable(v, 64) {
        return String::new();
    }
    let mut b = [0u8; 64];
    if !crate::pool::copy(v, &mut b) {
        return String::new();
    }
    b.iter().map(|&c| if (0x20..0x7F).contains(&c) { c as char } else { '.' }).collect()
}

fn type_name(v: usize) -> String {
    if v < 0x10000 || !crate::pool::readable(v, 0x18) {
        return format!("{v:#x}");
    }
    if let Some(named) = word(v + 0x10)
        && named & 3 != 1
        && named & !7 != 0
        && let Some(hash) = word32((named & !7) + 0x18)
    {
        return format!("type:{hash:08x}");
    }
    match class_of(v) {
        Some(c) => format!("of:{c:08x}"),
        None => format!("{v:#x}"),
    }
}

/// The fields of a registered object: words from +8, a pointer to a VM
/// object shown with its class.
fn dump(object: usize, len: usize) -> String {
    let mut out = Vec::new();
    for off in (8..8 + len).step_by(8) {
        let Some(w) = word(object + off) else { break };
        let class = (w >= 0x10000).then(|| class_of(w)).flatten();
        out.push(match class {
            Some(c) => format!("+{:02X}:->{c:08x}@{w:x}", off - 8),
            None => format!("+{:02X}:{:08x}_{:08x}", off - 8, (w >> 32) as u32, w as u32),
        });
    }
    out.join(" ")
}

fn describe(tiles: &[Tile]) -> String {
    tiles
        .iter()
        .map(|t| format!("{:08x}/{:08x}/{:016x}{}", t.id, t.label, t.icon, if t.enabled { "" } else { " off" }))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The title's native first, then a look at what it did.
fn run(which: usize, cell: usize, ctx: usize) {
    // SAFETY: set before the entry was patched; the trampoline does what the
    // title's entry did.
    let go: extern "system" fn(usize, usize) = unsafe { std::mem::transmute(TRAMPOLINES[which].load(Ordering::Acquire)) };
    go(cell, ctx);
    if HOOKED.load(Ordering::Acquire) {
        let _ = std::panic::catch_unwind(|| after(which, cell));
    }
}

extern "system" fn on_register(cell: usize, ctx: usize) {
    run(REGISTER, cell, ctx)
}
extern "system" fn on_unregister(cell: usize, ctx: usize) {
    run(UNREGISTER, cell, ctx)
}
extern "system" fn on_field(cell: usize, ctx: usize) {
    run(FIELD, cell, ctx)
}
extern "system" fn on_cleared(cell: usize, ctx: usize) {
    run(CLEARED, cell, ctx)
}
extern "system" fn on_text(cell: usize, ctx: usize) {
    run(TEXT, cell, ctx)
}
extern "system" fn on_type(cell: usize, ctx: usize) {
    run(TYPE, cell, ctx)
}
extern "system" fn on_type_field(cell: usize, ctx: usize) {
    run(TYPE_FIELD, cell, ctx)
}

fn hook() -> Result<(), String> {
    let base = crate::pool::title().ok_or("not the build of the game this is for")?;
    let ons: [usize; 7] = [
        on_register as *const () as usize,
        on_unregister as *const () as usize,
        on_field as *const () as usize,
        on_cleared as *const () as usize,
        on_text as *const () as usize,
        on_type as *const () as usize,
        on_type_field as *const () as usize,
    ];
    let list: Vec<(&Entry, usize)> = HOOKS.iter().zip(ons).collect();
    let ready = entry_hook::prepare(base, &list)?;
    for (t, at) in TRAMPOLINES.iter().zip(&ready.trampolines) {
        t.store(*at, Ordering::Release);
    }
    HOOKED.store(true, Ordering::Release);
    match entry_hook::commit(ready) {
        Ok(h) => {
            *UNDO.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
            Ok(())
        }
        Err(e) => {
            HOOKED.store(false, Ordering::Release);
            Err(e)
        }
    }
}

fn vm_checks(base: usize) -> Result<(), String> {
    for (what, (rva, bytes)) in [
        ("new", NEW),
        ("array store", STORE),
        ("field notify", NOTIFY_FIELD),
        ("appended notify", NOTIFY_APPENDED),
        ("removed notify", NOTIFY_REMOVED),
    ] {
        let mut now = vec![0u8; bytes.len()];
        if !crate::pool::copy(base + rva, &mut now) || now != bytes {
            return Err(format!("the VM's {what} is not as expected"));
        }
    }
    Ok(())
}

/// Before the mod unloads: our tiles out of a live grid, the entries back.
pub fn unhook() {
    if !HOOKED.load(Ordering::Acquire) {
        return;
    }
    if let (Some(home), true) = (home(), WRITABLE.load(Ordering::Acquire)) {
        let ours: Vec<u32> = with(|s| s.apps.iter().map(|a| a.label).collect());
        // Taking a tile out allocates nothing; the UI lock keeps the UI out.
        let _ = std::panic::catch_unwind(|| {
            if let Some(base) = crate::pool::title() {
                for label in ours {
                    if let Some(i) = read_grid(home).ok().and_then(|t| t.iter().position(|t| t.label == label)) {
                        let _ = remove_at(base, home, i as u32);
                    }
                }
            }
        });
    }
    if let Some(home) = home() {
        let _ = std::panic::catch_unwind(|| restore_focus(home, |f| {
            notify_field(f);
        }));
    }
    HOOKED.store(false, Ordering::Release);
    if let Some(h) = UNDO.lock().unwrap_or_else(|e| e.into_inner()).take() {
        entry_hook::restore(&h);
    }
    if let Some(h) = APPEND_UNDO.lock().unwrap_or_else(|e| e.into_inner()).take() {
        APPEND_LOG.store(false, Ordering::Release);
        entry_hook::restore(&h);
    }
    HOME.store(0, Ordering::Release);
    FILLING.store(false, Ordering::Release);
    mark_borrowed(&[], &[]);
}

pub fn available() -> bool {
    HOOKED.load(Ordering::Acquire)
}

/// Once the title's scripts run: the hooks; then what they saw, to the log.
pub fn tick(m: &larp_mod_api::Mod) {
    if !TRIED.swap(true, Ordering::AcqRel) {
        match hook() {
            Ok(()) => m.log("game home: the phone's home screen is followed (register, unregister, field, cleared, text, type, type field)"),
            Err(e) => m.log(&format!("game home: no hooks: {e}")),
        }
        if let Some(base) = crate::pool::title() {
            match vm_checks(base) {
                Ok(()) => WRITABLE.store(true, Ordering::Release),
                Err(e) => m.log(&format!("game home: tiles stay as they are: {e}")),
            }
        }
    }
    let lines = with(|s| std::mem::take(&mut s.lines));
    for l in lines {
        m.log(&l);
    }
}

// ---- the name of a focused app of ours ----------------------------------
//
// The home shows the focused app's name from three fields the script fills
// for its own apps only: the label (+0x44), the spoken label (+0x48) and
// whether the name shows (+0x90). While one of ours has the focus they get
// its label; what the script had is put back when the focus goes.

const FIELD_INPUTS: usize = 0x40;
const FIELD_FOCUS_LABEL: usize = 0x44;
const FIELD_SPOKEN_LABEL: usize = 0x48;
const FIELD_SHOW_NAME: usize = 0x90;
const EVENT_FOCUS: u32 = 0x9847_50E7;
const EVENT_FOCUS_LOST: u32 = 0xDA4D_50F6;
const EVENT_ACTION: u32 = 0xB841_988C;
const ACTION_EXIT: u32 = 0xDE4D_21CB;

#[derive(Clone, Copy)]
struct Focus {
    id: u32,
    label: u32,
    before: [u32; 2],
    shown_before: u8,
}

static FOCUS: Mutex<Option<Focus>> = Mutex::new(None);

fn focus_slot() -> std::sync::MutexGuard<'static, Option<Focus>> {
    FOCUS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's field notify, called where the UI lock is already held.
fn notify_held(field: usize) {
    if let Some(base) = crate::pool::title() {
        // SAFETY: the title's field notify (compared): `(field)`.
        let f: extern "system" fn(usize) = unsafe { std::mem::transmute(base + NOTIFY_FIELD.0) };
        f(field);
    }
}

fn restore_focus(home: usize, notify: fn(usize)) {
    let Some(f) = focus_slot().take() else { return };
    for (i, off) in [FIELD_FOCUS_LABEL, FIELD_SPOKEN_LABEL].into_iter().enumerate() {
        if word32(home + off) == Some(f.label) {
            put32(home + off, f.before[i]);
            notify(home + off);
        }
    }
    if byte(home + FIELD_SHOW_NAME) == Some(1) && f.shown_before != 1 {
        // SAFETY: the home's flag, read just before.
        unsafe { *((home + FIELD_SHOW_NAME) as *mut u8) = f.shown_before };
        notify(home + FIELD_SHOW_NAME);
    }
}

/// A record of the phone's event channel, from `game_phone`'s peek (on the
/// script's thread, with the UI lock held), before the script reads it.
// ---- tiles that open a stock app's screen --------------------------------

/// Where our borrowing tiles stand in the grid, for the hook to read without
/// a lock: (grid index << 32 | our id) and the stock id the tile carries.
static BORROWED: [(AtomicU64, AtomicU32); MOST_APPS] =
    [const { (AtomicU64::new(0), AtomicU32::new(0)) }; MOST_APPS];

/// After a fill (or with nothing, at unhook): the slots of our borrowing
/// tiles, found by their labels (ours alone).
fn mark_borrowed(grid: &[Tile], apps: &[App]) {
    let mut at = 0;
    for a in apps.iter().filter(|a| a.borrow != 0) {
        if let Some(i) = grid.iter().position(|t| t.label == a.label && t.id == a.borrow)
            && at < MOST_APPS
        {
            BORROWED[at].1.store(a.borrow, Ordering::Release);
            BORROWED[at].0.store((i as u64) << 32 | a.id as u64, Ordering::Release);
            at += 1;
        }
    }
    for slot in &BORROWED[at..] {
        slot.0.store(0, Ordering::Release);
        slot.1.store(0, Ordering::Release);
    }
}

/// A record as we read it: a focus on one of our borrowing tiles carries the
/// stock id the tile has; it becomes our id (the record itself is untouched).
pub(crate) fn translate(raw: [u32; 3]) -> [u32; 3] {
    let [ty, index, hash] = raw;
    if (ty == EVENT_FOCUS || ty == EVENT_FOCUS_LOST) && hash != 0 {
        for (slot, stock) in &BORROWED {
            let v = slot.load(Ordering::Acquire);
            if v != 0 && (v >> 32) as u32 == index && stock.load(Ordering::Acquire) == hash {
                return [ty, index, v as u32];
            }
        }
    }
    raw
}

/// Whether `app` is one of our tiles that opens a stock screen.
pub(crate) fn borrows(app: u32) -> bool {
    app != 0 && BORROWED.iter().any(|(s, _)| { let v = s.load(Ordering::Acquire); v != 0 && v as u32 == app })
}

/// Our borrowing app's screen opened (on) or closed: its texts go on or off.
pub(crate) fn screen(app: u32, on: bool) {
    let Some((owner, texts, extra)) =
        with(|s| s.apps.iter().find(|a| a.id == app).map(|a| (a.owner.clone(), a.texts.clone(), a.rows)))
    else {
        // Its resource stopped while the screen was open: the forced rows
        // still go, or the real Settings screen keeps them.
        if !on {
            rows_arm(0, notify_held);
        }
        return;
    };
    // Called from the peek, which holds the UI lock.
    rows_arm(if on && extra > 0 { usize::from(extra) + 1 } else { 0 }, notify_held);
    for (label, words) in &texts {
        if on {
            let _ = crate::game_text::set(&owner, *label, words);
        } else {
            crate::game_text::clear(&owner, *label);
        }
    }
}

/// The texts `owner`'s app `name` shows while its borrowed screen is open.
pub fn screen_texts(owner: &str, name: &str, texts: Vec<(u32, String)>) -> Result<(), String> {
    if texts.len() > 64 {
        return Err("at most 64 texts".into());
    }
    with(|s| {
        let a = s.apps.iter_mut().find(|a| a.owner == owner && a.name == name).ok_or("no such app")?;
        a.texts = texts;
        Ok(())
    })
}

// ---- more rows on the borrowed Settings screen ----------------------------
//
// The Settings screen has a plug-in section the script shows only in some
// saves: a section title (label 4E692A09) and up to two plug-in rows (the
// first's label 22D8A919). Its data object holds bools for them: section
// shown, row 1 shown, row 2 shown, in the bytes 8, 7 and 6 before the first
// row's label (VISE's finding: `phone.label_rows`, `game_ui.cpp`). While a
// screen of ours is up they are set to 1 and notified; the script's own
// values are kept (also when it writes them again) and put back after.

/// The first plug-in row's label, and where its bools start before it.
pub const PLUGIN_ROW: u32 = 0x22D8_A919;
/// A changed row count for the open screen (count + 1), set at the next field
/// notify (the script's thread).
static REARM: AtomicU32 = AtomicU32::new(0);
const ROWS_BACK: usize = 8;

#[derive(Default)]
struct RowForce {
    /// How many bools to set (0: none; 2: the section and row 1; 3: row 2 too).
    count: usize,
    /// Where the label sits (0: not found yet in this screen).
    at: usize,
    /// Where it sat when last found (kept across opens).
    last: usize,
    saved: [u8; 3],
}

static ROWS: Mutex<RowForce> = Mutex::new(RowForce { count: 0, at: 0, last: 0, saved: [0; 3] });

fn rows() -> std::sync::MutexGuard<'static, RowForce> {
    ROWS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The bools before the label at `at`, if they all read as bools.
fn row_bools(at: usize, count: usize) -> Option<[u8; 3]> {
    let mut out = [0u8; 3];
    for (i, b) in out.iter_mut().enumerate().take(count) {
        *b = byte(at - ROWS_BACK + i).filter(|&v| v <= 1)?;
    }
    Some(out)
}

/// The script notified `field`: the plug-in row's label found (its bools to
/// 1), or one of the bools written again (ours back over a 0).
fn rows_notified(field: usize) {
    let mut put = Vec::new();
    {
        let mut g = rows();
        if g.count == 0 {
            // Kept for a later open that wants rows: the script writes the
            // label only when it builds the object.
            if let Some(at) = [0usize, 2, 4].into_iter().map(|s| field + s).find(|&a| word32(a) == Some(PLUGIN_ROW)) {
                g.last = at;
            }
            return;
        }
        let count = g.count;
        // The label may sit after a short field in the same notify.
        let found = [0usize, 2, 4].into_iter().map(|s| field + s).find(|&a| word32(a) == Some(PLUGIN_ROW));
        if let Some(at) = found {
            let Some(now) = row_bools(at, count) else { return };
            if g.at != at {
                g.saved = now;
                g.at = at;
                note(format!("game home: the plug-in row's label is at {at:#x}, its rows were {:?}", &now[..count]));
            }
            put.extend((0..count).filter(|&i| now[i] == 0).map(|i| at - ROWS_BACK + i));
        } else if g.at != 0 && (g.at - ROWS_BACK..g.at - ROWS_BACK + count).contains(&field) {
            let i = field - (g.at - ROWS_BACK);
            let Some(v) = byte(field).filter(|&v| v <= 1) else { return };
            g.saved[i] = v;
            if v == 0 && word32(g.at) == Some(PLUGIN_ROW) {
                put.push(field);
            }
        }
    }
    for at in put {
        // SAFETY: a bool of the screen's data object, read just before.
        unsafe { *(at as *mut u8) = 1 };
        notify_field(at);
    }
}

/// Our screen opened (`count` bools to set) or closed (0): on close the
/// script's values go back. `notify` is how to notify (the peek holds the
/// UI lock).
fn rows_arm(count: usize, notify: fn(usize)) {
    let mut g = rows();
    let (at, saved, had, last) = (g.at, g.saved, g.count, if g.at != 0 { g.at } else { g.last });
    *g = RowForce { count, last, ..RowForce::default() };
    // The script writes the label only when it builds the object the first
    // time: on a later open, the place found before is used again, while the
    // label still sits there.
    let mut put = Vec::new();
    if count > 0
        && last != 0
        && word32(last) == Some(PLUGIN_ROW)
        && let Some(now) = row_bools(last, count)
    {
        g.at = last;
        g.saved = now;
        put.extend((0..count).filter(|&i| now[i] == 0).map(|i| last - ROWS_BACK + i));
    }
    drop(g);
    if at != 0 && had != 0 && word32(at) == Some(PLUGIN_ROW) {
        for i in 0..had {
            let b = at - ROWS_BACK + i;
            if byte(b).is_some_and(|v| v <= 1 && v != saved[i]) {
                // SAFETY: the bool read just before.
                unsafe { *(b as *mut u8) = saved[i] };
                notify(b);
            }
        }
    }
    for b in put {
        // SAFETY: a bool of the screen's data object, read just before.
        unsafe { *(b as *mut u8) = 1 };
        notify(b);
    }
}

/// How many extra rows `owner`'s app `name` shows on its borrowed Settings
/// screen: 0, 1 (the section title and one row) or 2.
pub fn screen_rows(owner: &str, name: &str, extra: u8) -> Result<(), String> {
    if extra > 2 {
        return Err("rows: 0, 1 or 2 extra rows".into());
    }
    with(|s| {
        let a = s.apps.iter_mut().find(|a| a.owner == owner && a.name == name).ok_or("no such app")?;
        if a.borrow != crate::game_phone::SETTINGS {
            return Err("extra rows are the Settings screen's only".into());
        }
        let changed = a.rows != extra;
        a.rows = extra;
        if changed && crate::game_phone::open_app() == a.id {
            REARM.store(u32::from(extra) + 1, Ordering::Release);
        }
        Ok(())
    })
}

// ---- a longer list: the Settings screen's Ringtone page --------------------
//
// Row 1 of the Settings screen opens its Ringtone page: a list of 11 rows
// (field +0x90 of the Settings object; wrappers 3300f2b0 holding items
// 4b8d3a8d whose label at +0x10 wins over their own words). An app with a
// list lets that row through; once the page is built (its first row has the
// focus) its items get our labels and the list is cut to our rows. When the
// page closes the script gets its labels and length back; if the object moved
// meanwhile, that happens when the Settings screen is next seen.

const HEAD_LABEL: u32 = 0x0C71_08C0;
const SUB_LABEL: u32 = 0x8C61_189D;
const SETTINGS_CLASS: u32 = 0x4503_D726;
const SETTINGS_HEAD: usize = 0x40;
const SETTINGS_LIST: usize = 0x90;
/// Where the first plug-in row's label sits in the object.
const SETTINGS_PLUGIN_LABEL: usize = 0x58;
const PAGE_LIST_CLASS: u32 = 0x847B_8FC4;
const PAGE_STORAGE_CLASS: u32 = 0xE4BF_15E8;
const PAGE_WRAPPER_CLASS: u32 = 0x3300_F2B0;
const PAGE_ITEM_CLASS: u32 = 0x4B8D_3A8D;
const PAGE_ITEM_LABEL: usize = 0x10;
/// The page's rows in the title (one per ringtone).
pub const MOST_LIST_ROWS: usize = 11;

/// The Settings object where its head was last notified.
static SETTINGS_AT: AtomicUsize = AtomicUsize::new(0);
/// Rows changed while the page is up: filled again at the next notify.
static PAGE_REFILL: AtomicBool = AtomicBool::new(false);

struct PageForce {
    /// The script's labels, by row.
    labels: Vec<u32>,
    /// Its length, and ours.
    count: u32,
    cut: u32,
    /// What fills the page now (0: none).
    app: u32,
    /// The script's values are still to be put back.
    dirty: bool,
}

static PAGE: Mutex<PageForce> = Mutex::new(PageForce { labels: Vec::new(), count: 0, cut: 0, app: 0, dirty: false });

fn page() -> std::sync::MutexGuard<'static, PageForce> {
    PAGE.lock().unwrap_or_else(|e| e.into_inner())
}

struct PageList {
    field: usize,
    list: usize,
    storage: usize,
    count: u32,
    changes: u32,
    length: u32,
}

/// The Settings object now: where its head was notified, or where its plug-in
/// row's label was (that one is notified each time the screen is built).
fn settings_object() -> Option<usize> {
    let r = rows();
    let (at, last) = (r.at, r.last);
    drop(r);
    let mut found = None;
    for o in [SETTINGS_AT.load(Ordering::Acquire), at.wrapping_sub(SETTINGS_PLUGIN_LABEL), last.wrapping_sub(SETTINGS_PLUGIN_LABEL)] {
        if o >= 0x10000 && class_of(o) == Some(SETTINGS_CLASS) && word32(o + SETTINGS_PLUGIN_LABEL) == Some(PLUGIN_ROW) {
            found = Some(o);
            break;
        }
    }
    if let Some(o) = found {
        SETTINGS_AT.store(o, Ordering::Release);
    }
    found
}

fn page_list(object: usize) -> Option<PageList> {
    if object == 0 || class_of(object) != Some(SETTINGS_CLASS) {
        return None;
    }
    let field = object + SETTINGS_LIST;
    let list = word(field).filter(|&l| l != 0)?;
    if class_of(list) != Some(PAGE_LIST_CLASS) {
        return None;
    }
    let storage = word(list + LIST_STORAGE).filter(|&s| s != 0)?;
    if class_of(storage) != Some(PAGE_STORAGE_CLASS) {
        return None;
    }
    let p = PageList {
        field,
        list,
        storage,
        count: word32(list + LIST_COUNT)?,
        changes: word32(list + LIST_CHANGES)?,
        length: word32(storage + ARRAY_LENGTH)?,
    };
    (p.count <= p.length && p.length <= 64).then_some(p)
}

fn page_item(p: &PageList, i: u32) -> Option<usize> {
    let wrapper = word(p.storage + ARRAY_ELEMENTS + i as usize * 8).filter(|&w| w != 0)?;
    if class_of(wrapper) != Some(PAGE_WRAPPER_CLASS) {
        return None;
    }
    let item = word(wrapper + WRAPPER_ITEM).filter(|&i| i != 0)?;
    (class_of(item) == Some(PAGE_ITEM_CLASS)).then_some(item)
}

/// `notify_field` as a `fn(usize)`.
fn notify_quiet(field: usize) {
    let _ = notify_field(field);
}

/// The title's notifies, with the UI lock held (`held`) or taken here.
fn page_notify(held: bool, field: usize) {
    if held { notify_held(field) } else { let _ = notify_field(field); }
}

fn page_appended(held: bool, field: usize) {
    if held {
        if let Some(base) = crate::pool::title() {
            // SAFETY: the title's list-appended notify (compared): `(field)`.
            let f: extern "system" fn(usize) = unsafe { std::mem::transmute(base + NOTIFY_APPENDED.0) };
            f(field);
        }
    } else {
        let _ = notify_appended(field);
    }
}

fn page_removed(held: bool, field: usize, index: u32) {
    if held {
        if let Some(base) = crate::pool::title() {
            // SAFETY: the title's list-removed notify (compared): `(field, index)`.
            let f: extern "system" fn(usize, u32) = unsafe { std::mem::transmute(base + NOTIFY_REMOVED.0) };
            f(field, index);
        }
    } else {
        let _ = notify_removed(field, index);
    }
}

/// Our labels into the page's items, the list cut to our rows.
fn page_fill(g: &mut PageForce, app: u32, labels: &[u32], held: bool) -> Result<u32, String> {
    let object = settings_object().ok_or_else(|| {
        let at = SETTINGS_AT.load(Ordering::Acquire);
        let r = rows();
        format!(
            "no Settings object (head at {at:#x}: class {:08x}; plug-in label at {:#x}/{:#x})",
            class_of(at).unwrap_or(0),
            r.at,
            r.last
        )
    })?;
    let p = page_list(object).ok_or("the Settings list is not as expected")?;
    let items: Vec<usize> = (0..p.count).map(|i| page_item(&p, i)).collect::<Option<_>>().ok_or("a row is not an item")?;
    let n = labels.len().min(items.len()) as u32;
    *g = PageForce {
        labels: items.iter().map(|&it| word32(it + PAGE_ITEM_LABEL).unwrap_or(0)).collect(),
        count: p.count,
        cut: n,
        app,
        dirty: true,
    };
    for (it, &label) in items.iter().zip(labels) {
        put32(it + PAGE_ITEM_LABEL, label);
        page_notify(held, it + PAGE_ITEM_LABEL);
    }
    if n < p.count {
        // The rows after ours stay in the array (alive), out of the count.
        put32(p.list + LIST_COUNT, n);
        put32(p.list + LIST_CHANGES, p.changes.wrapping_add(1));
        for i in (n..p.count).rev() {
            page_removed(held, p.field, i);
        }
    }
    Ok(n)
}

/// The script's labels and length back: whether done.
fn page_restore(g: &mut PageForce, held: bool) -> bool {
    if !g.dirty {
        return true;
    }
    let Some(object) = settings_object() else { return false };
    let Some(p) = page_list(object) else { return false };
    if p.count == g.cut && g.count > g.cut && g.count <= p.length && (g.cut..g.count).all(|i| page_item(&p, i).is_some()) {
        let mut changes = p.changes;
        for i in g.cut..g.count {
            changes = changes.wrapping_add(1);
            put32(p.list + LIST_COUNT, i + 1);
            put32(p.list + LIST_CHANGES, changes);
            page_appended(held, p.field);
        }
    }
    if let Some(p) = page_list(object) {
        for (i, &label) in g.labels.iter().enumerate() {
            if let Some(it) = page_item(&p, i as u32)
                && word32(it + PAGE_ITEM_LABEL) != Some(label)
            {
                put32(it + PAGE_ITEM_LABEL, label);
                page_notify(held, it + PAGE_ITEM_LABEL);
            }
        }
    }
    g.dirty = false;
    g.app = 0;
    true
}

/// The field hook: where the Settings object is now; a page left changed is
/// put back once no page of ours is up.
fn settings_notified(field: usize) {
    // A row count changed while our screen is up: set here, on the script's thread.
    if let r @ 1.. = REARM.swap(0, Ordering::AcqRel) {
        let n = (r - 1) as usize;
        rows_arm(if n > 0 { n + 1 } else { 0 }, notify_quiet);
    }
    if word32(field) == Some(HEAD_LABEL)
        && word32(field + 4) == Some(SUB_LABEL)
        && let Some(object) = field.checked_sub(SETTINGS_HEAD)
        && class_of(object) == Some(SETTINGS_CLASS)
    {
        SETTINGS_AT.store(object, Ordering::Release);
        let mut g = page();
        if g.dirty && !crate::game_phone::list_filled() && page_restore(&mut g, false) {
            note("game home: the Settings list page is the script's again (after a move)".into());
        }
    }
    if MIX_PENDING.swap(false, Ordering::AcqRel) {
        match mix_add() {
            Ok(s) => note(format!("game home: mix: {s}")),
            Err(e) => note(format!("game home: mix not added: {e}")),
        }
    }
    if PAGE_REFILL.swap(false, Ordering::AcqRel) && crate::game_phone::list_filled() {
        mix_remove(false);
        let app = page().app;
        let Some((owner, rows, labels)) = page_rows(app) else { return };
        words_for(&owner, &rows, &labels);
        let mut g = page();
        if page_restore(&mut g, false) {
            match page_fill(&mut g, app, &labels, false) {
                Ok(n) => note(format!("game home: list page shows {n} rows again")),
                Err(e) => note(format!("game home: list page not filled again: {e}")),
            }
        }
    }
}

fn page_rows(app: u32) -> Option<(String, Vec<String>, Vec<u32>)> {
    with(|s| {
        s.apps
            .iter()
            .find(|a| a.id == app && !a.list.is_empty())
            .map(|a| (a.owner.clone(), a.list.clone(), (0..a.list.len()).map(|i| a.list_labels[2 * i + a.list_bank]).collect()))
    })
}

fn words_for(owner: &str, rows: &[String], labels: &[u32]) {
    for (label, words) in labels.iter().zip(rows) {
        let _ = crate::game_text::set(owner, *label, words);
    }
}

/// Whether row 1 of `app`'s borrowed screen opens a list of its own.
pub(crate) fn has_list(app: u32) -> bool {
    with(|s| s.apps.iter().any(|a| a.id == app && !a.list.is_empty()))
}

/// The list page of `app` was built (`on`) or left: from the phone's event
/// peek, which holds the UI lock.
pub(crate) fn list_page(app: u32, on: bool) {
    let mut g = page();
    if !on {
        mix_remove(true);
        if g.dirty && !page_restore(&mut g, true) {
            note("game home: the list page goes back when the Settings screen is next seen".into());
        }
        return;
    }
    let Some((owner, rows, labels)) = page_rows(app) else { return };
    words_for(&owner, &rows, &labels);
    if g.dirty && !page_restore(&mut g, true) {
        note("game home: list page not filled: the last one is not back yet".into());
        return;
    }
    match page_fill(&mut g, app, &labels, true) {
        Ok(n) => note(format!("game home: list page shows {n} of {} rows", g.count)),
        Err(e) => {
            g.dirty = false;
            note(format!("game home: list page not filled: {e}"));
        }
    }
}

/// `owner`'s app `name` (borrowing the Settings screen) has a list page with
/// `rows` (at most 11; none: row 1 is a row like the others).
pub fn screen_list(owner: &str, name: &str, rows: Vec<String>) -> Result<(), String> {
    if rows.len() > MOST_LIST_ROWS {
        return Err(format!("list: at most {MOST_LIST_ROWS} rows"));
    }
    let have = with(|s| {
        let a = s.apps.iter().find(|a| a.owner == owner && a.name == name).ok_or("no such app")?;
        if a.borrow != crate::game_phone::SETTINGS {
            return Err("a list page is the Settings screen's only");
        }
        Ok(a.list_labels.len() / 2)
    })?;
    // Labels of our own, once per row and app (outside the app lock).
    let mut more = Vec::new();
    for i in have..rows.len() {
        for bank in ["a", "b"] {
            more.push(crate::game_text::label(&format!("sixm {owner} {name} row {i} {bank}"))?);
        }
    }
    let (id, changed) = with(|s| {
        let a = s.apps.iter_mut().find(|a| a.owner == owner && a.name == name).ok_or("no such app")?;
        a.list_labels.extend(more);
        let changed = a.list != rows;
        if changed {
            a.list_bank ^= 1;
        }
        a.list = rows;
        Ok::<_, String>((a.id, changed))
    })?;
    if changed && crate::game_phone::list_filled() && crate::game_phone::open_app() == id {
        PAGE_REFILL.store(true, Ordering::Release);
    }
    Ok(())
}

/// `owner`'s app `name` shows its own picture (a key from `game_picture`).
pub fn app_icon(owner: &str, name: &str, key: u64) -> Result<(), String> {
    with(|s| {
        let a = s.apps.iter_mut().find(|a| a.owner == owner && a.name == name).ok_or("no such app")?;
        a.icon_key = key;
        Ok(())
    })
}

/// Whether `app` is a tile of the home grid: a stock app or one of ours.
pub(crate) fn is_tile(app: u32) -> bool {
    crate::game_phone::known_stock(app) || with(|s| s.apps.iter().any(|a| a.id == app))
}

pub(crate) fn phone_event(raw: [u32; 3]) {
    if !WRITABLE.load(Ordering::Acquire) {
        return;
    }
    let Some(home) = home() else { return };
    let [kind, _index, hash] = raw;
    if byte(home + FIELD_INPUTS) != Some(1) || (kind == EVENT_ACTION && hash == ACTION_EXIT) {
        restore_focus(home, notify_held);
        return;
    }
    if kind == EVENT_FOCUS_LOST {
        if focus_slot().is_some_and(|f| f.id == hash) {
            restore_focus(home, notify_held);
        }
        return;
    }
    if kind != EVENT_FOCUS {
        return;
    }
    restore_focus(home, notify_held);
    let Some(label) = with(|s| s.apps.iter().find(|a| a.id == hash).map(|a| a.label)) else { return };
    let (Some(l), Some(n), Some(v)) =
        (word32(home + FIELD_FOCUS_LABEL), word32(home + FIELD_SPOKEN_LABEL), byte(home + FIELD_SHOW_NAME))
    else {
        return;
    };
    *focus_slot() = Some(Focus { id: hash, label, before: [l, n], shown_before: v });
    put32(home + FIELD_FOCUS_LABEL, label);
    put32(home + FIELD_SPOKEN_LABEL, label);
    // SAFETY: the home's flag, read just before.
    unsafe { *((home + FIELD_SHOW_NAME) as *mut u8) = 1 };
    for off in [FIELD_FOCUS_LABEL, FIELD_SPOKEN_LABEL, FIELD_SHOW_NAME] {
        notify_held(home + off);
    }
}

/// The script wrote a home field: while ours has the focus, its name stays.
fn keep_focus(home: usize, off: usize) {
    if !matches!(off, FIELD_FOCUS_LABEL | FIELD_SPOKEN_LABEL | FIELD_SHOW_NAME) {
        return;
    }
    let mut g = focus_slot();
    let Some(f) = g.as_mut() else { return };
    let at = home + off;
    if off == FIELD_SHOW_NAME {
        let Some(now) = byte(at).filter(|&b| b != 1) else { return };
        f.shown_before = now;
        // SAFETY: the home's flag, read just before.
        unsafe { *(at as *mut u8) = 1 };
    } else {
        let Some(now) = word32(at).filter(|&v| v != f.label) else { return };
        f.before[usize::from(off == FIELD_SPOKEN_LABEL)] = now;
        put32(at, f.label);
    }
    drop(g);
    notify_field(at);
}

// ---- what resources ask for -------------------------------------------

/// The id of `owner`'s app `name`: a hash that is no stock app's.
pub fn app_id(owner: &str, name: &str) -> u32 {
    let mut id = crate::game_text::joaat(&format!("sixm app {owner}/{name}"));
    let stock: Vec<u32> = with(|s| s.stock.iter().map(|t| t.id).collect());
    while id == 0 || stock.contains(&id) || crate::game_phone::known_stock(id) {
        id = id.wrapping_mul(0x9E37_79B9).wrapping_add(1);
    }
    id
}

fn name_ok(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `owner` puts an app in the grid (or changes it): its id. It shows from
/// the next time the phone fills its home screen.
pub fn app_add(owner: &str, name: &str, words: &str, icon_of: u32, dot: bool, borrow: u32) -> Result<u32, String> {
    if borrow != 0 && !crate::game_phone::known_stock(borrow) {
        return Err("borrow: a stock app's id".into());
    }
    if !available() {
        return Err("the phone's home screen is not followed".into());
    }
    if !name_ok(name) {
        return Err("name: 1 to 32 letters, digits, - or _".into());
    }
    let label = crate::game_text::label(words)?;
    let id = app_id(owner, name);
    with(|s| {
        if let Some(a) = s.apps.iter_mut().find(|a| a.owner == owner && a.name == name) {
            a.label = label;
            a.icon_of = icon_of;
            a.dot = dot;
            a.borrow = borrow;
            return Ok(());
        }
        if s.apps.len() >= MOST_APPS {
            return Err(format!("at most {MOST_APPS} apps"));
        }
        s.apps.push(App { owner: owner.to_owned(), name: name.to_owned(), id, label, icon_of, dot, borrow, texts: Vec::new(), icon_key: 0, rows: 0, list: Vec::new(), list_labels: Vec::new(), list_bank: 0 });
        Ok(())
    })?;
    // A launch of a tile without a screen opens nothing: it is `taken`.
    if let Err(e) = crate::game_phone::take(owner, id, borrow == 0) {
        with(|s| s.apps.retain(|a| a.id != id));
        return Err(e);
    }
    Ok(id)
}

/// `owner`'s app goes (from the next fill).
pub fn app_remove(owner: &str, name: &str) -> bool {
    let gone: Vec<u32> = with(|s| {
        let ids = s.apps.iter().filter(|a| a.owner == owner && a.name == name).map(|a| a.id).collect();
        s.apps.retain(|a| !(a.owner == owner && a.name == name));
        ids
    });
    for id in &gone {
        let _ = crate::game_phone::take(owner, *id, false);
        crate::game_picture::unswap(*id);
        gallery_drop(owner, *id);
    }
    !gone.is_empty()
}

/// `owner` hides a stock app's tile (from the next fill), or shows it again.
pub fn hide(owner: &str, app: u32, on: bool) -> Result<bool, String> {
    with(|s| {
        let had = s.hidden.iter().any(|h| h.0 == owner && h.1 == app);
        if on && !had {
            if s.hidden.len() >= MOST_HIDDEN {
                return Err(format!("at most {MOST_HIDDEN} hidden apps"));
            }
            if s.apps.iter().any(|a| a.id == app) {
                return Err("not a stock app".into());
            }
            s.hidden.push((owner.to_owned(), app));
        } else if !on {
            s.hidden.retain(|h| !(h.0 == owner && h.1 == app));
        }
        Ok(on != had)
    })
}

/// A resource stopped: its apps and hides go (from the next fill).
pub fn release(owner: &str) {
    with(|s| {
        for a in s.apps.iter().filter(|a| a.owner == owner) {
            crate::game_picture::unswap(a.id);
        }
        s.apps.retain(|a| a.owner != owner);
        s.hidden.retain(|h| h.0 != owner);
    });
    gallery_drop(owner, 0);
}

/// `mod sixm gamephone home|grid|add|remove|hide|show`.
pub fn command(args: &[&str]) -> Result<String, String> {
    match args {
        ["home"] => Ok(with(|s| {
            format!(
                "game home: hooks {} | tiles {} | home {} | contacts {} | filling {} | fills {} | calls reg {} unreg {} field {} cleared {} text {} | apps [{}] | hidden [{}] | fields [{}]",
                if available() { "in" } else { "not in" },
                if WRITABLE.load(Ordering::Acquire) { "writable" } else { "read only" },
                home().map_or("none".into(), |h| format!("{h:#x}")),
                match CONTACTS.load(Ordering::Acquire) { 0 => "none".into(), c => format!("{c:#x}") },
                filling(),
                FILLS.load(Ordering::Acquire),
                CALLS[0].load(Ordering::Relaxed),
                CALLS[1].load(Ordering::Relaxed),
                CALLS[2].load(Ordering::Relaxed),
                CALLS[3].load(Ordering::Relaxed),
                CALLS[4].load(Ordering::Relaxed),
                s.apps.iter().map(|a| format!("{:08x} {} by {}", a.id, a.name, a.owner)).collect::<Vec<_>>().join(", "),
                s.hidden.iter().map(|h| format!("{:08x} by {}", h.1, h.0)).collect::<Vec<_>>().join(", "),
                s.fields.iter().map(|(o, n)| format!("+{o:X}x{n}")).collect::<Vec<_>>().join(" "),
            )
        })),
        ["inventory", on @ ("on" | "off")] => {
            INVENTORY_LOG.store(*on == "on", Ordering::Release);
            Ok(format!("game ui: inventory to the log {on}"))
        }
        ["inventory", "save"] => {
            let path = std::env::temp_dir().join("sixm-ui-inventory.txt");
            let text = with(|s| s.inventory.join("\n"));
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(format!("game ui: inventory saved to {}", path.display()))
        }
        ["inventory"] | ["inventory", "show"] => Ok(with(|s| {
            format!("game ui: {} entries | {}", s.inventory.len(), s.inventory.join(" | "))
        })),
        ["fieldlog", on] => {
            FIELD_LOG.store(*on == "on", Ordering::Release);
            Ok(format!("game ui: field notifies to the log {on}"))
        }
        ["poke", size @ ("8" | "32"), at, value] => {
            // Research only: one write to a script object, then its notify.
            let at = usize::from_str_radix(at.trim_start_matches("0x"), 16).map_err(|_| "poke: hex address")?;
            let v = u32::from_str_radix(value.trim_start_matches("0x"), 16).map_err(|_| "poke: hex value")?;
            let wide = *size == "32";
            if !crate::pool::readable(at, 4) {
                return Err("poke: not readable".into());
            }
            let mut q = POKES.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() >= 16 {
                return Err("poke: 16 waiting already".into());
            }
            q.push((at, v, wide));
            Ok(format!("poke {size} {at:#x} = {v:#x}: at the next field notify (the phone must be open)"))
        }
        ["listat", at] => {
            let list = usize::from_str_radix(at.trim_start_matches("0x"), 16).map_err(|_| "listat: hex address")?;
            let out = ui_locked(|_| -> Result<String, String> {
                let storage = word(list + LIST_STORAGE).filter(|&s| s != 0).ok_or("no storage")?;
                let count = word32(list + LIST_COUNT).ok_or("count unreadable")?;
                let room = word32(storage + ARRAY_ROOM).ok_or("room unreadable")?;
                let length = word32(storage + ARRAY_LENGTH).ok_or("length unreadable")?;
                let mut s = format!("list {list:#x} class {:08x} storage {storage:#x} class {:08x} count {count} length {length} room {room}", class_of(list).unwrap_or(0), class_of(storage).unwrap_or(0));
                for i in 0..count.min(24) {
                    let e = word(storage + ARRAY_ELEMENTS + i as usize * 8).unwrap_or(0);
                    s.push_str(&format!(" | [{i}] {e:#x} {:08x}: {}", class_of(e).unwrap_or(0), if e >= 0x10000 { dump(e, 0x40) } else { String::new() }));
                }
                Ok(s)
            })
            .ok_or("the UI lock faulted")??;
            Ok(out)
        }
        ["dumpat", at, rest @ ..] => {
            let at = usize::from_str_radix(at.trim_start_matches("0x"), 16).map_err(|_| "dumpat: hex address")?;
            let len = rest.first().and_then(|l| l.parse::<usize>().ok()).unwrap_or(0x80).clamp(8, 0x200);
            let out = ui_locked(|_| dump(at.saturating_sub(8), len)).ok_or("the UI lock faulted")?;
            Ok(format!("memory at {at:#x}: {out}"))
        }
        ["asked", what] => crate::game_picture::asked_command(what),
        ["swap", app, from, to] => {
            let app = crate::game_phone::parse_app(app).ok_or("app: 8 hex digits")?;
            let key = |k: &str| u64::from_str_radix(k.trim_start_matches("0x"), 16).map_err(|_| "a key: 16 hex digits".to_owned());
            crate::game_picture::swap(app, key(from)?, key(to)?)?;
            Ok(format!("game picture: app {app:08x} shows {to} in place of {from} while it is open"))
        }
        ["appended", what] => appended_command(what),
        ["mix", what] => mix_command(what),
        ["deep", name] => {
            let name = crate::game_phone::parse_app(name).ok_or("name: 8 hex digits")?;
            *DEEP.lock().unwrap_or_else(|e| e.into_inner()) = Some((name, 0, 0, 0));
            Ok(format!("game ui: {name:08x} is walked when it is next registered, and again a little later"))
        }
        ["objects"] => Ok(with(|s| {
            s.objects.iter().map(|o| format!("{:08x}/{:08x}", o.0, o.1)).collect::<Vec<_>>().join(" ")
        })),
        ["dump", name, rest @ ..] => {
            let name = crate::game_phone::parse_app(name).ok_or("name: 8 hex digits")?;
            let len = rest.first().and_then(|l| l.parse::<usize>().ok()).unwrap_or(0x80).clamp(8, 0x200);
            let (class, object) =
                with(|s| s.objects.iter().find(|o| o.0 == name).map(|o| (o.1, o.2))).ok_or("not registered (yet)")?;
            let fields = ui_locked(|_| {
                if class_of(object) == Some(class) { Ok(dump(object, len)) } else { Err("gone or moved".to_owned()) }
            })
            .ok_or("the UI lock faulted")??;
            Ok(format!("object {name:08x} class {class:08x}: {fields}"))
        }
        ["grid"] => {
            let home = home().ok_or("no home screen registered yet (open the phone once)")?;
            let tiles = ui_locked(|_| read_grid(home)).ok_or("the UI lock faulted")??;
            Ok(format!("game grid: {} tiles: {}", tiles.len(), describe(&tiles)))
        }
        ["borrow", name, app, words @ ..] if !words.is_empty() => {
            let stock = crate::game_phone::parse_app(app).ok_or("app: 8 hex digits")?;
            let id = app_add("console", name, &words.join(" "), stock, false, stock)?;
            Ok(format!("game home: app {name} is {id:08x}; it opens {stock:08x}'s screen from the next fill"))
        }
        ["rows", name, n] => {
            let n: u8 = n.parse().map_err(|_| "rows: 0, 1 or 2")?;
            screen_rows("console", name, n)?;
            Ok(format!("game home: app {name} shows {n} extra rows on its screen"))
        }
        ["picture", name, path] => {
            let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
            let key = crate::game_picture::load("console", name, &bytes)?;
            Ok(format!("game home: picture {name} is {key:016x}; it goes into the store at the next tick"))
        }
        ["icon", app, picture] => {
            let key = crate::game_picture::key_for(&format!("sixm_console_{picture}"));
            app_icon("console", app, key)?;
            Ok(format!("game home: app {app} shows picture {key:016x} from the next fill"))
        }
        ["pictures"] => Ok(crate::game_picture::status()),
        ["texts", name, pairs @ ..] => {
            let mut texts = Vec::new();
            for p in pairs {
                let (l, w) = p.split_once('=').ok_or("texts: label=words (_ for a space)")?;
                let l = crate::game_text::parse_label(l).ok_or("label: 8 hex digits or a name")?;
                texts.push((l, w.replace('_', " ")));
            }
            let n = texts.len();
            screen_texts("console", name, texts)?;
            Ok(format!("game home: app {name} shows {n} texts on its screen"))
        }
        ["add", name, words @ ..] if !words.is_empty() => {
            let id = app_add("console", name, &words.join(" "), 0, false, 0)?;
            Ok(format!("game home: app {name} is {id:08x}; it shows when the phone fills its home screen again"))
        }
        ["remove", name] => Ok(format!("game home: app {name} {}", if app_remove("console", name) { "goes" } else { "was not there" })),
        [verb @ ("hide" | "show"), app] => {
            let id = crate::game_phone::parse_app(app).ok_or("app: 8 hex digits")?;
            hide("console", id, *verb == "hide")?;
            Ok(format!("game home: {id:08x} {} from the next fill", if *verb == "hide" { "hidden" } else { "shown" }))
        }
        _ => Err("gamephone home|grid|add <name> <words>|remove <name>|hide <app>|show <app>|inventory [on|off|show]|objects|dump <name> [bytes]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hooked_entries_can_move() {
        for h in &HOOKS {
            assert!(entry_hook::movable(h.bytes, h.moved), "{}", h.what);
        }
    }

    #[test]
    fn app_names_are_plain() {
        assert!(name_ok("taxi"));
        assert!(name_ok("rp-bank_2"));
        assert!(!name_ok(""));
        assert!(!name_ok("with space"));
        assert!(!name_ok(&"x".repeat(33)));
    }

    #[test]
    fn app_ids_are_per_resource_and_never_a_stock_app() {
        let a = app_id("rp-taxi", "taxi");
        assert_eq!(a, app_id("rp-taxi", "taxi"));
        assert_ne!(a, app_id("rp-bank", "taxi"));
        assert!(!crate::game_phone::known_stock(a));
    }

    #[test]
    fn a_borrowing_tile_is_named_by_its_place_in_the_grid() {
        let tile = |id, label| Tile { id, label, icon: 0, dot: false, enabled: true };
        let settings = 0xA4FE_B6F7;
        let ours = App { owner: "t".into(), name: "taxi".into(), id: 0x1234_5678, label: 0x5358_4D01, icon_of: settings, dot: false, borrow: settings, texts: Vec::new(), icon_key: 0, rows: 0, list: Vec::new(), list_labels: Vec::new(), list_bank: 0 };
        let grid = [tile(0xDE4C_1007, 1), tile(settings, 2), tile(settings, 0x5358_4D01)];
        mark_borrowed(&grid, std::slice::from_ref(&ours));
        // The stock tile stays itself; ours (index 2) becomes our id.
        assert_eq!(translate([EVENT_FOCUS, 1, settings]), [EVENT_FOCUS, 1, settings]);
        assert_eq!(translate([EVENT_FOCUS, 2, settings]), [EVENT_FOCUS, 2, 0x1234_5678]);
        assert_eq!(translate([EVENT_FOCUS, 2, 0]), [EVENT_FOCUS, 2, 0]);
        assert!(borrows(0x1234_5678));
        mark_borrowed(&[], &[]);
        assert_eq!(translate([EVENT_FOCUS, 2, settings]), [EVENT_FOCUS, 2, settings]);
        assert!(!borrows(0x1234_5678));
    }

    #[test]
    fn apps_and_hides_end_with_their_resource() {
        with(|s| {
            s.apps.push(App { owner: "t1".into(), name: "a".into(), id: 1, label: 2, icon_of: 0, dot: false, borrow: 0, texts: Vec::new(), icon_key: 0, rows: 0, list: Vec::new(), list_labels: Vec::new(), list_bank: 0 });
            s.hidden.push(("t1".into(), 0xDAAF_4950));
        });
        release("t1");
        with(|s| {
            assert!(!s.apps.iter().any(|a| a.owner == "t1"));
            assert!(!s.hidden.iter().any(|h| h.0 == "t1"));
        });
    }
}

// ---- research: an object tree as the script has it ----------------------

/// A list's class (the home grid's, the Settings lists').
const DEEP_LIST: u32 = 0x847b_8fc4;

/// The object `name` was registered: walk it now and arm the later walk.
fn deep_registered(name: u32, class: u32, object: usize) {
    let mut g = DEEP.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = g.as_mut()
        && d.0 == name
    {
        *d = (name, object, class, 240);
        drop(g);
        deep_note(name, "at its registration", object);
    }
}

/// From the field hook: the later walk, if the object is still where it was.
fn deep_later() {
    let mut g = DEEP.lock().unwrap_or_else(|e| e.into_inner());
    let Some(d) = g.as_mut() else { return };
    if d.3 == 0 {
        return;
    }
    d.3 -= 1;
    if d.3 != 0 {
        return;
    }
    let (name, object, class) = (d.0, d.1, d.2);
    *g = None;
    drop(g);
    if class_of(object) == Some(class) {
        deep_note(name, "a little later", object);
    } else {
        note(format!("game ui: deep {name:08x}: moved before the later walk"));
    }
}

fn deep_note(name: u32, when: &str, object: usize) {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    deep_walk(object, "root".into(), 0, &mut seen, &mut out);
    note(format!("game ui: deep {name:08x} {when}: {} objects", out.len()));
    for line in out {
        note(format!("game ui: deep {line}"));
    }
}

fn deep_walk(at: usize, path: String, depth: u32, seen: &mut std::collections::HashSet<usize>, out: &mut Vec<String>) {
    if out.len() >= 400 || !seen.insert(at) {
        return;
    }
    let class = class_of(at).unwrap_or(0);
    out.push(format!("{path} {class:08x}@{at:x}: {}", dump(at, 0x80)));
    if depth >= 5 {
        return;
    }
    if class == DEEP_LIST {
        let Some(storage) = word(at + LIST_STORAGE).filter(|&s| s >= 0x10000) else { return };
        let count = word32(at + LIST_COUNT).unwrap_or(0).min(12);
        out.push(format!("{path}.list count {count} storage {:08x}@{storage:x}", class_of(storage).unwrap_or(0)));
        for i in 0..count as usize {
            if let Some(e) = word(storage + ARRAY_ELEMENTS + i * 8).filter(|&e| e >= 0x10000 && class_of(e).is_some()) {
                deep_walk(e, format!("{path}[{i}]"), depth + 1, seen, out);
            }
        }
        return;
    }
    for off in (8..8 + 0x80).step_by(8) {
        let Some(w) = word(at + off) else { break };
        if w >= 0x10000 && class_of(w).is_some() {
            deep_walk(w, format!("{path}+{:02X}", off - 8), depth + 1, seen, out);
        }
    }
}

/// From the phone's event peek (the script's thread, as a key comes): the
/// later walk at once, if the object was registered and is still there.
pub(crate) fn deep_peek() {
    let mut g = DEEP.lock().unwrap_or_else(|e| e.into_inner());
    let Some(d) = g.as_mut() else { return };
    if d.1 == 0 || d.3 == 0 {
        return;
    }
    d.3 = 1;
    drop(g);
    deep_later();
}

/// `owner`'s app `name` shows our picture `to` in place of the title's `from`
/// while it is open (`to` 0: the title's again).
pub fn screen_picture(owner: &str, name: &str, from: u64, to: u64) -> Result<(), String> {
    let id = with(|s| s.apps.iter().find(|a| a.owner == owner && a.name == name).map(|a| a.id)).ok_or("no such app")?;
    crate::game_picture::swap(id, from, to)
}

// ---- research: lists the scripts append to (`gamephone appended on|off`) --

/// The UI's list-appended notify `(field)` (compared): the scripts' list
/// natives end in it, and so do our own appends.
const APPEND_HOOK: Entry = Entry { what: "list appended", rva: NOTIFY_APPENDED.0, bytes: NOTIFY_APPENDED.1, moved: 7 };
static APPEND_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static APPEND_UNDO: Mutex<Option<entry_hook::Hooked>> = Mutex::new(None);
static APPEND_LOG: AtomicBool = AtomicBool::new(false);
/// The Gallery's data object (class) and its two lists' offsets.
const GALLERY_CLASS: u32 = 0xc3de_74ca;
const GALLERY_LISTS: [usize; 2] = [0x38, 0x40];

extern "system" fn on_appended(field: usize) {
    let _ = std::panic::catch_unwind(|| mix_capture(field));
    // A Gallery of ours: the new element made ours, or taken out again
    // before the UI hears of it.
    if !std::panic::catch_unwind(|| gallery_appended(field)).unwrap_or(true) {
        return;
    }
    // SAFETY: set before the entry was changed; the title's notify.
    let go: extern "system" fn(usize) = unsafe { std::mem::transmute(APPEND_TRAMPOLINE.load(Ordering::Acquire)) };
    go(field);
    if APPEND_LOG.load(Ordering::Acquire) {
        let _ = std::panic::catch_unwind(|| appended_seen(field));
    }
}

/// After an append: whose list it is; for the Gallery, the new element's tree.
fn appended_seen(field: usize) {
    let list = word(field).unwrap_or(0);
    let count = if list >= 0x10000 { word32(list + LIST_COUNT).unwrap_or(0) } else { 0 };
    let owner = GALLERY_LISTS.iter().find_map(|&off| {
        let o = field.checked_sub(off)?;
        (class_of(o) == Some(GALLERY_CLASS)).then_some((o, off))
    });
    let Some((object, off)) = owner else {
        note(format!("game ui: appended {field:#x} list {:08x} count {count}", class_of(list).unwrap_or(0)));
        return;
    };
    let Some(storage) = word(list + LIST_STORAGE).filter(|&s| s >= 0x10000) else { return };
    let length = word32(storage + ARRAY_LENGTH).unwrap_or(0);
    note(format!("game ui: appended gallery {object:#x} +{off:#x} count {count} length {length}"));
    for i in 0..count.min(12) as usize {
        let Some(w) = word(storage + ARRAY_ELEMENTS + i * 8).filter(|&e| e >= 0x10000) else { continue };
        let item = word(w + 8).filter(|&e| e >= 0x10000 && class_of(e).is_some());
        note(format!(
            "game ui:   [{i}] {:08x} {} | {}",
            class_of(w).unwrap_or(0),
            dump(w, 0x10),
            item.map_or(String::new(), |it| format!("{:08x} {}", class_of(it).unwrap_or(0), dump(it, 0x80)))
        ));
    }
}

fn appended_command(what: &str) -> Result<String, String> {
    match what {
        "on" => {
            append_hook()?;
            APPEND_LOG.store(true, Ordering::Release);
            Ok("game ui: list appends to the log on".into())
        }
        "off" => {
            APPEND_LOG.store(false, Ordering::Release);
            Ok("game ui: list appends to the log off".into())
        }
        _ => Err("appended: on or off".into()),
    }
}

/// The list-appended hook, once (research and Galleries of ours).
fn append_hook() -> Result<(), String> {
    let mut undo = APPEND_UNDO.lock().unwrap_or_else(|e| e.into_inner());
    if undo.is_none() {
        let base = crate::pool::title().ok_or("the title is not loaded")?;
        let ready = entry_hook::prepare(base, &[(&APPEND_HOOK, on_appended as *const () as usize)])?;
        APPEND_TRAMPOLINE.store(ready.trampolines[0], Ordering::Release);
        *undo = Some(entry_hook::commit(ready)?);
    }
    Ok(())
}

// ---- a Gallery of our own (`phone.screen_gallery`) ------------------------
//
// The Gallery's script fills two lists of its data object (class c3de74ca):
// +0x38 the albums (one card each: item class 442472e1, its picture key at
// fields +0x18, its title's label at +0x20), +0x40 the photos of the album
// chosen (item class 8a649aa8, the picture key at +0x18; the photo grid and
// the full-screen viewer both show it). Each append ends in the UI's
// list-appended notify, which we see first: while an app of ours borrows the
// Gallery, the new element gets our picture and title before the UI reads it,
// and an element past ours is taken out again (count and change counter set
// back, no notify): the UI never shows it. The script is told the album with
// the most photos was chosen (STOCK_ALBUM), so an album of ours has as many
// slots as that one; which of ours was chosen is kept here.

/// Item classes of an album card and a photo.
const ALBUM_CLASS: u32 = 0x4424_72e1;
const PHOTO_CLASS: u32 = 0x8a64_9aa8;
/// Fields of both: the picture key, and (albums) the title's label.
const GALLERY_KEY: usize = 0x18;
const ALBUM_LABEL: usize = 0x20;
/// The stock album the script fills when one of ours is chosen: free roam's
/// second ("Randy"), the one with the most photos.
const STOCK_ALBUM: u32 = 1;
pub const MOST_ALBUMS: usize = 3;
pub const MOST_PHOTOS: usize = 64;

struct Album {
    label: u32,
    cover: u64,
    photos: Vec<u64>,
}

struct Gallery {
    owner: String,
    app: u32,
    albums: Vec<Album>,
}

static GALLERIES: Mutex<Vec<Gallery>> = Mutex::new(Vec::new());
/// Where in a Gallery of ours the phone is: 0 albums, 1 photos, 2 a photo.
static GALLERY_LEVEL: AtomicU32 = AtomicU32::new(0);
/// The album of ours chosen last.
static GALLERY_ALBUM: AtomicU32 = AtomicU32::new(0);
/// Photo slots the script gave the last album (for the log).
static GALLERY_SLOTS: AtomicU32 = AtomicU32::new(0);

fn galleries() -> std::sync::MutexGuard<'static, Vec<Gallery>> {
    GALLERIES.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_gallery(app: u32) -> bool {
    app != 0 && galleries().iter().any(|g| g.app == app)
}

/// `owner`'s app `name` (borrowing the Gallery) shows these albums only:
/// (title, cover key or 0 for its first photo, photo keys).
pub fn screen_gallery(owner: &str, name: &str, albums: Vec<(String, u64, Vec<u64>)>) -> Result<(), String> {
    if albums.len() > MOST_ALBUMS {
        return Err(format!("gallery: at most {MOST_ALBUMS} albums"));
    }
    if albums.iter().any(|a| a.2.len() > MOST_PHOTOS) {
        return Err(format!("gallery: at most {MOST_PHOTOS} photos an album"));
    }
    let id = with(|s| {
        let a = s.apps.iter().find(|a| a.owner == owner && a.name == name).ok_or("no such app")?;
        if a.borrow != crate::game_phone::GALLERY {
            return Err("an app borrowing the Gallery (screen 1a7e17bc) only");
        }
        Ok(a.id)
    })?;
    append_hook()?;
    let mut made = Vec::new();
    for (i, (title, cover, photos)) in albums.into_iter().enumerate() {
        let label = crate::game_text::label(&format!("sixm {owner} {name} album {i}"))?;
        crate::game_text::set(owner, label, &title)?;
        let cover = if cover != 0 { cover } else { photos.first().copied().unwrap_or(0) };
        made.push(Album { label, cover, photos });
    }
    let mut g = galleries();
    g.retain(|g| g.app != id);
    g.push(Gallery { owner: owner.to_owned(), app: id, albums: made });
    Ok(())
}

/// An app's or a resource's Galleries go (app 0: all of `owner`'s).
fn gallery_drop(owner: &str, app: u32) {
    galleries().retain(|g| !(g.owner == owner && (app == 0 || g.app == app)));
}

/// A phone event in a Gallery of ours (from the peek, UI lock held): the
/// index the script is to read instead, if it changes.
pub(crate) fn gallery_event(kind: crate::game_phone::Kind, before: u32, after: u32, index: u32) -> Option<u32> {
    use crate::game_phone::Kind;
    match kind {
        Kind::Launch if is_gallery(after) => {
            GALLERY_LEVEL.store(0, Ordering::Release);
            None
        }
        Kind::Select if is_gallery(before) => {
            if GALLERY_LEVEL.load(Ordering::Acquire) == 0 {
                GALLERY_ALBUM.store(index, Ordering::Release);
                GALLERY_SLOTS.store(0, Ordering::Release);
                GALLERY_LEVEL.store(1, Ordering::Release);
                Some(STOCK_ALBUM)
            } else {
                GALLERY_LEVEL.store(2, Ordering::Release);
                None
            }
        }
        Kind::Back if is_gallery(before) => {
            let l = GALLERY_LEVEL.load(Ordering::Acquire);
            GALLERY_LEVEL.store(l.saturating_sub(1), Ordering::Release);
            None
        }
        _ => None,
    }
}

/// Before the UI hears of an append: whether it is to (false: the element
/// was taken out again).
fn gallery_appended(field: usize) -> bool {
    let app = crate::game_phone::open_app();
    if app == 0 {
        return true;
    }
    let g = galleries();
    let Some(gallery) = g.iter().find(|g| g.app == app) else { return true };
    let Some(off) = GALLERY_LISTS.iter().copied().find(|&off| field.checked_sub(off).and_then(class_of) == Some(GALLERY_CLASS)) else {
        return true;
    };
    let Some(list) = word(field).filter(|&l| l >= 0x10000) else { return true };
    let (Some(count), Some(changes)) = (word32(list + LIST_COUNT), word32(list + LIST_CHANGES)) else { return true };
    if count == 0 || count > 256 {
        return true;
    }
    let Some(storage) = word(list + LIST_STORAGE).filter(|&s| s >= 0x10000) else { return true };
    let at = count - 1;
    let Some(item) = word(storage + ARRAY_ELEMENTS + at as usize * 8)
        .filter(|&w| w >= 0x10000)
        .and_then(|w| word(w + WRAPPER_ITEM))
        .filter(|&i| i >= 0x10000)
    else {
        return true;
    };
    let f = item + 8;
    let ours = if off == GALLERY_LISTS[0] {
        if class_of(item) != Some(ALBUM_CLASS) {
            return true;
        }
        gallery.albums.get(at as usize).map(|a| {
            put64(f + GALLERY_KEY, a.cover as usize);
            put32(f + ALBUM_LABEL, a.label);
        })
    } else {
        if class_of(item) != Some(PHOTO_CLASS) {
            return true;
        }
        if count == 1 {
            GALLERY_SLOTS.store(0, Ordering::Release);
        }
        GALLERY_SLOTS.fetch_add(1, Ordering::AcqRel);
        let album = GALLERY_ALBUM.load(Ordering::Acquire) as usize;
        gallery.albums.get(album).and_then(|a| a.photos.get(at as usize)).map(|&k| put64(f + GALLERY_KEY, k as usize))
    };
    if ours.is_some() {
        return true;
    }
    // Past ours: out again, as if never appended (it stays in the array,
    // alive, until the script's next append takes its place).
    put32(list + LIST_COUNT, at);
    put32(list + LIST_CHANGES, changes.wrapping_sub(1));
    false
}

/// For the log: photo slots the script gave the album chosen last.
pub(crate) fn gallery_note() -> Option<String> {
    let slots = GALLERY_SLOTS.swap(0, Ordering::AcqRel);
    (slots != 0).then(|| {
        let album = GALLERY_ALBUM.load(Ordering::Acquire);
        let want = galleries()
            .iter()
            .find(|g| g.app == crate::game_phone::open_app())
            .and_then(|g| g.albums.get(album as usize).map(|a| a.photos.len()))
            .unwrap_or(0);
        format!("game home: gallery album {album}: {want} photos of ours, the script appended {slots} (the slots there are)")
    })
}

// ---- research: an element of another app in a list (`gamephone mix`) -----
//
// Every list of the phone's UI is the same: list 847b8fc4, storage e4bf15e8,
// wrapper 3300f2b0 (+0x08 the item, +0x10 the item's type hash), only the
// item's class differs. `mix on` puts a Gallery album card (its classes and
// fields kept from the Gallery's last fill) after the rows of the Settings
// list page shown now (one of ours: its choices do not reach the script), at
// the next field notify (the script's thread). `mix off`, or leaving the
// page, takes it out again. Does the UI draw it, and how?

struct MixModel {
    wrapper_class: usize,
    item_class: usize,
    word: usize,
    /// The item's fields +0x00..+0x28: ids, picture key, title label.
    fields: [u8; 0x28],
}

static MIX_MODEL: Mutex<Option<MixModel>> = Mutex::new(None);
static MIX_PENDING: AtomicBool = AtomicBool::new(false);
/// The card in the page: (slot, where the parked row went, it), 0: none.
static MIX_AT: Mutex<Option<(u32, u32, usize)>> = Mutex::new(None);

fn mix_capture(field: usize) {
    let Some(object) = field.checked_sub(GALLERY_LISTS[0]) else { return };
    if class_of(object) != Some(GALLERY_CLASS) {
        return;
    }
    let Some(list) = word(field).filter(|&l| l >= 0x10000) else { return };
    let Some(storage) = word(list + LIST_STORAGE).filter(|&s| s >= 0x10000) else { return };
    let Some(w) = word(storage + ARRAY_ELEMENTS).filter(|&w| w >= 0x10000) else { return };
    let Some(item) = word(w + WRAPPER_ITEM).filter(|&i| i >= 0x10000) else { return };
    if class_of(item) != Some(ALBUM_CLASS) {
        return;
    }
    let (Some(wc), Some(ic), Some(wd)) = (word(w), word(item), word(w + WRAPPER_WORD)) else { return };
    let mut fields = [0u8; 0x28];
    if !crate::pool::copy(item + 8, &mut fields) {
        return;
    }
    *MIX_MODEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(MixModel { wrapper_class: wc, item_class: ic, word: wd, fields });
}

/// On the script's thread, no UI lock held: the card after the page's rows.
fn mix_add() -> Result<String, String> {
    let base = crate::pool::title().ok_or("no title")?;
    let (wclass, iclass, wword, fields) = {
        let m = MIX_MODEL.lock().unwrap_or_else(|e| e.into_inner());
        let m = m.as_ref().ok_or("no album card seen yet: open a Gallery once")?;
        (m.wrapper_class, m.item_class, m.word, m.fields)
    };
    if MIX_AT.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return Err("a card is in already".into());
    }
    let object = settings_object().ok_or("no Settings object")?;
    let p = page_list(object).ok_or("no Settings list")?;
    let room = word32(p.storage + ARRAY_ROOM).ok_or("room")?;
    let slot = p.count;
    // Past the page's own rows (the script's count before ours cut it) the
    // array holds only leftovers nobody reads: park there.
    let own = { let g = page(); if g.dirty { g.count } else { p.count } };
    let tail = if own > slot { own } else { p.length };
    if tail >= room || tail >= p.length.max(slot + 1) && tail >= room {
        return Err(format!("no room: count {} own {own} length {} room {room}", p.count, p.length));
    }
    // The row parked at `slot` (cut by our page) moves past the length.
    let parked = word(p.storage + ARRAY_ELEMENTS + slot as usize * 8).unwrap_or(0);
    if slot < tail && parked != 0 {
        vm_store(base, p.storage, tail, parked);
        put32(p.storage + ARRAY_LENGTH, p.length.max(tail + 1));
    }
    let wrapper = vm_new(base, wclass).ok_or("wrapper alloc")?;
    let p = page_list(object).ok_or("list moved")?;
    vm_store(base, p.storage, slot, wrapper);
    put32(p.storage + ARRAY_LENGTH, p.length.max(slot + 1));
    let item = vm_new(base, iclass).ok_or("item alloc")?;
    let p = page_list(object).ok_or("list moved")?;
    let live = word(p.storage + ARRAY_ELEMENTS + slot as usize * 8).filter(|&w| w != 0).ok_or("wrapper lost")?;
    // SAFETY: the item was just made; an album item has at least these fields.
    unsafe { std::ptr::copy_nonoverlapping(fields.as_ptr(), (item + 8) as *mut u8, fields.len()) };
    put64(live + WRAPPER_ITEM, item);
    put64(live + WRAPPER_WORD, wword);
    for off in [0x00, GALLERY_KEY, ALBUM_LABEL] {
        notify_field(item + 8 + off);
    }
    *MIX_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some((slot, if parked != 0 { tail } else { 0 }, parked));
    put32(p.list + LIST_COUNT, slot + 1);
    put32(p.list + LIST_CHANGES, p.changes.wrapping_add(1));
    if !notify_appended(p.field) {
        return Err("append notify faulted".into());
    }
    let label = u32::from_le_bytes([fields[0x20], fields[0x21], fields[0x22], fields[0x23]]);
    Ok(format!(
        "album card (type {:08x}, label {label:08x}) at row {slot} of the Settings list page (rows {} → {})",
        wword as u32,
        p.count,
        slot + 1
    ))
}

/// The card out again (before the page goes back to the script).
fn mix_remove(held: bool) {
    let Some((slot, parked_at, parked)) = MIX_AT.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let Some(base) = crate::pool::title() else { return };
    let Some(object) = settings_object() else { return };
    let Some(p) = page_list(object) else { return };
    if p.count == slot + 1 {
        put32(p.list + LIST_COUNT, slot);
        put32(p.list + LIST_CHANGES, p.changes.wrapping_add(1));
        page_removed(held, p.field, slot);
    }
    if parked != 0 && parked_at != 0 {
        let now = word(p.storage + ARRAY_ELEMENTS + parked_at as usize * 8).unwrap_or(0);
        vm_store(base, p.storage, slot, now);
        vm_store(base, p.storage, parked_at, 0);
    }
    note("game home: mix: the album card is out again".into());
}

fn mix_command(what: &str) -> Result<String, String> {
    match what {
        "on" => {
            if MIX_MODEL.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
                return Err("no album card seen yet: open a Gallery (Demo Photos) once".into());
            }
            append_hook()?;
            MIX_PENDING.store(true, Ordering::Release);
            Ok("game ui: an album card goes into the Settings list page at the next field notify (move the focus there)".into())
        }
        "off" => {
            MIX_PENDING.store(false, Ordering::Release);
            Ok("game ui: the card goes when the page is left".into())
        }
        _ => Err("mix: on or off".into()),
    }
}
