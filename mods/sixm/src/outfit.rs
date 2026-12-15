// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), mp/src/sync/players/looks.rs and crates/gottwoapples-game/src/ped/looks.rs, by TideOPL, GPL-3.0-or-later.
//! Players' clothes. Each game reads what its own player wears and sends the
//! items' hashes; the others dress that player's puppet in them.
//!
//! Reading the inventory and putting an item on are title functions with no
//! native, so this works on the one build they were found in and does
//! nothing on another.

#[path = "outfit_queue.rs"]
mod queue;
#[path = "outfit_variants.rs"]
mod variants;
#[path = "outfit_hat.rs"]
mod hat;
#[path = "barber.rs"]
mod barber;
#[allow(unused_imports)]
pub use variants::{active_variants, variant_context};

use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, game};

/// The build: its headers' time stamp and image size.
const STAMP: u32 = 0x6af7_83d4;
const SIZE: u32 = 0x0b06_d000;

const LOCK: usize = 0x4B40;
const UNLOCK: usize = 0x4D9_DAB0;
const NATIVE_LOCK: usize = 0xAAD_44E0;
const PED_OBJECT: usize = 0x526_E340;
const INVENTORY: usize = 0x4D_D470;
const DESCRIBE: usize = 0x1A6_7930;
const PUT_ON: usize = 0x279_7AE0;
/// Each function's first bytes, so a different or patched title is left alone.
const FIRST_BYTES: [(usize, [u8; 8]); 4] = [
    (PED_OBJECT, [0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x86, 0x8f]),
    (INVENTORY, [0x48, 0x83, 0xec, 0x28, 0xe8, 0x17, 0x00, 0x00]),
    (DESCRIBE, [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28]),
    (PUT_ON, [0x56, 0x57, 0x48, 0x81, 0xec, 0x98, 0x00, 0x00]),
];

/// The most items sent or put on.
const MOST: usize = queue::MAX_LOOKS_ITEMS;
/// Most items one look puts on the wire. Older clients inspect at most 32 and
/// take old clothes off only once the whole list is confirmed, so a longer list
/// would leave them stuck on the old look. Until support for more is negotiated,
/// a look over this limit is not sent (as on main) and the last one stands.
const WIRE_ITEMS: usize = 32;
/// Wire cap on `LookVariants::pairs` so older 32-cap servers and clients keep
/// colour variants and `preset` intact instead of dropping the whole payload.
const WIRE_VARIANT_PAIRS: usize = 32;
/// A puppet is looked over this often, and items not on yet are tried again.
const AGAIN: Duration = Duration::from_secs(3);
/// The normal colour key, put on when no key is wanted.
const BASE_VARIANT: u32 = 0x44e2_1c90;

unsafe extern "system" {
    fn VirtualQuery(at: *const u8, info: *mut [usize; 6], size: usize) -> usize;
    fn ReadProcessMemory(process: isize, at: *const u8, to: *mut u8, size: usize, got: *mut usize) -> i32;
}

/// The value at `at`, if it can be read. `ReadProcessMemory` on ourselves
/// fails on a bad address. (Asking `VirtualQuery` first cost most of a
/// second per look at an inventory in the title's address space.)
fn read<T: Copy>(at: usize) -> Option<T> {
    if at < 0x10000 {
        return None;
    }
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0usize;
    // SAFETY: copies into a buffer of T's size; -1 is this process.
    let ok = unsafe { ReadProcessMemory(-1, at as *const u8, value.as_mut_ptr().cast(), size_of::<T>(), &mut got) };
    // SAFETY: all of it was written; T is plain data here.
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { value.assume_init() })
}

/// The title's image, found by its headers.
fn base() -> Option<usize> {
    static BASE: OnceLock<Option<usize>> = OnceLock::new();
    *BASE.get_or_init(|| {
        let is = |start: usize| {
            let pe = start + read::<u32>(start + 0x3C).unwrap_or(0).min(0x300) as usize;
            read::<u16>(start) == Some(0x5A4D) && read::<u32>(pe) == Some(0x4550) && read::<u32>(pe + 8) == Some(STAMP) && read::<u32>(pe + 24 + 56) == Some(SIZE)
        };
        let checked = |start: usize| FIRST_BYTES.iter().all(|(rva, bytes)| read::<[u8; 8]>(start + rva) == Some(*bytes)).then_some(start);
        // Found already, without the walk below.
        if let Some(start) = crate::pool::title().filter(|&b| is(b)) {
            return checked(start);
        }
        let mut at = 0x10000usize;
        let mut info = [0usize; 6];
        // SAFETY: walks the address space by asking about it.
        while unsafe { VirtualQuery(at as *const u8, &mut info, size_of_val(&info)) } != 0 {
            let (start, allocation, region) = (info[0], info[1], info[3]);
            if start == allocation && is(start) {
                return checked(start);
            }
            at = start.checked_add(region)?;
        }
        None
    })
}

/// The same locally catalogued, type-four preset constructor used during
/// CREATE_PED default resolution. Only a model and preset *key* arrive over
/// the network. The title regenerates every other byte locally.
pub(crate) fn spawn_preset_descriptor(model:u64, preset:u32) -> Option<[u32;3]> {
    if model == 0 || preset == 0 { return None; }
    let b = base()?;
    const LOOKUP: usize = 0x0BF810;
    const BUILD: usize = 0x27946F0;
    if read::<[u8;8]>(b+LOOKUP)? != [0x56,0x57,0x55,0x53,0x48,0x85,0xc9,0x74]
        || read::<[u8;8]>(b+BUILD)? != [0x56,0x48,0x83,0xec,0x20,0x48,0x89,0xce] { return None; }
    // Same lock as CREATE_PED wrapper +4BC8D12. Keep the model lookup and
    // constructor inside one lock lifetime. Everything passed out is by value.
    unsafe {
        let lock:extern "system" fn(usize)=std::mem::transmute(b+LOCK);
        let unlock:extern "system" fn(usize)=std::mem::transmute(b+UNLOCK);
        let lookup:extern "system" fn(u64,usize,u32)->usize=std::mem::transmute(b+LOOKUP);
        let build:extern "system" fn(*mut u32,u64,u32)->usize=std::mem::transmute(b+BUILD);
        lock(b+NATIVE_LOCK);
        let out = (||{
            let info=lookup(model,0,0);
            if info==0 || read::<u8>(info.checked_add(0x99)?)? & 7 != 6 {return None;}
            let local_model=read::<u64>(info.checked_add(0x60)?)?;
            if local_model!=model {return None;}
            let mut d=[0u32;3];
            build(d.as_mut_ptr(),local_model,preset);
            (d[0]==preset && d[2]&0xf==4 && d[2]&0x100==0).then_some(d)
        })();
        unlock(b+NATIVE_LOCK);
        out
    }
}

/// Calls `title+rva` under the native lock.
///
/// # Safety
/// `rva` is a function of this build and `a` what it takes.
unsafe fn call(base: usize, rva: usize, a: [u64; 6]) -> u64 {
    // SAFETY: the caller's.
    unsafe {
        let lock: extern "system" fn(usize) = std::mem::transmute(base + LOCK);
        let unlock: extern "system" fn(usize) = std::mem::transmute(base + UNLOCK);
        let f: extern "system" fn(u64, u64, u64, u64, u64, u64) -> u64 = std::mem::transmute(base + rva);
        lock(base + NATIVE_LOCK);
        let r = f(a[0], a[1], a[2], a[3], a[4], a[5]);
        unlock(base + NATIVE_LOCK);
        r
    }
}

fn ped_object(base: usize, ped: Guid) -> Option<usize> {
    let guid = ped;
    // SAFETY: the title's lookup of a ped by its guid (16 bytes).
    let object = unsafe { call(base, PED_OBJECT, [(&raw const guid) as u64, 0, 0, 0, 0, 0]) } as usize;
    read::<[u8; 160]>(object).map(|_| object)
}

fn wearing(m: &Mod, ped: Guid, item: u32) -> Option<bool> {
    m.call(n::_IS_PED_WEARING_CLOTHING_ITEM, &Args::new().guid(ped).hash(item)).map(|r| r.bool())
}

/// None means the current wardrobe is unknown, NOT a command to undress.
/// Only return a complete sample; sparse slots are normal, unreadable ones aren't.
pub fn worn(m: &Mod, ped: Guid) -> Option<Vec<u32>> {
    let mut items: Vec<_> = worn_slots(m, ped)?.into_iter().map(|(_, id)| id).collect();
    items.sort_unstable();
    items.dedup();
    Some(items)
}

fn worn_slots(m: &Mod, ped: Guid) -> Option<Vec<(u32, u32)>> {
    let base = base()?;
    let handle = read::<u32>(ped_object(base, ped)? + 156)?;
    // SAFETY: the title's lookup of a ped's inventory by its handle.
    let inventory = unsafe { call(base, INVENTORY, [u64::from(handle), 0, 0, 0, 0, 0]) } as usize;
    if inventory == 0 { return None; }
    let mut inspected = false;
    let mut items = Vec::new();
    for set in 0..8 {
        let s = read::<usize>(inventory + 112 + 8 * set)?;
        if s == 0 { continue; }
        let count = usize::from(read::<u16>(s + 16)?);
        if count > 512 { return None; }
        if count == 0 { continue; }
        let array = read::<usize>(s + 8)?;
        if array == 0 { return None; }
        for i in 0..count {
            let item = read::<usize>(array + 8 * i)?;
            if item == 0 { continue; }
            inspected = true;
            if read::<u8>(item + 68)? & 1 == 0 { continue; }
            let descriptor = read::<usize>(item + 56)?;
            let hash = read::<u32>(descriptor + 8)?;
            let slot = read::<u32>(item + 64)?;
            if hash != 0 && !items.contains(&(slot, hash)) && wearing(m, ped, hash)? {
                items.push((slot, hash));
                // Partial wardrobes must not cause removal of omitted garments.
                if items.len() > WIRE_ITEMS { return None; }
            }
        }
    }
    items.sort_unstable();
    inspected.then_some(items)
}

fn put_on(base: usize, object: usize, item: u32, keyed: Option<(u32,u32)>) -> bool {
    let (context, variant) = keyed.unwrap_or((0,0));
    let mut description = [0u32; 4];
    // SAFETY: fills the 12-byte description of an item.
    unsafe { call(base, DESCRIBE, [description.as_mut_ptr() as u64, u64::from(item), u64::from(context), u64::from(variant), 0, 0]) };
    if description[0] != item || item == 0 || (keyed.is_some() && (description[1] != variant || description[2] as u8 != ((context as u8) << 4 | 1))) {
        return false;
    }
    description[2] = description[2] & 0xFF00_FFFF | 0x000F_0000;
    let (mut out, list) = ([0u32; 4], [0u64; 4]);
    // SAFETY: as the title's own mask code calls it, with buffers of ours.
    unsafe { call(base, PUT_ON, [out.as_mut_ptr() as u64, object as u64, 1, description.as_ptr() as u64, 0, list.as_ptr() as u64]) };
    true // queued; only a later wearing read proves it was applied
}

/// Paced MetaPed apply queue shared across all remote puppets.
struct QueueState {
    tick: u64,
    queue: queue::MetaPedItemQueue,
}

static QUEUE: LazyLock<Mutex<QueueState>> = LazyLock::new(|| {
    Mutex::new(QueueState { tick: 0, queue: queue::MetaPedItemQueue::default() })
});

fn enqueue_put_on(
    ped: Guid,
    model: u64,
    item: u32,
    keyed: Option<(u32, u32)>,
) -> queue::EnqueueResult {
    QUEUE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .queue
        .enqueue(ped, model, item, keyed)
}

/// Whether a queued apply still belongs to the look `items`/`variants`: its
/// item is still wanted, and a colour key it carries is the one now wanted
/// (the base key when none is).
fn still_wanted(item: u32, keyed: Option<(u32, u32)>, items: &[u32], variants: &[(u32, u32)]) -> bool {
    items.iter().take(MOST).any(|&i| i == item)
        && keyed.is_none_or(|(_, v)| v == wanted_variant(item, variants).unwrap_or(BASE_VARIANT))
}

/// On a look change, drops what is still queued for `ped` from the old look,
/// so it cannot go on after the new look stopped tracking it. The ped's pacing
/// is left as it is.
fn reconcile_queue(q: &mut queue::MetaPedItemQueue, ped: Guid, items: &[u32], variants: &[(u32, u32)]) -> usize {
    q.reconcile_ped(ped, |item, keyed| still_wanted(item, keyed, items, variants))
}

/// Whether `item` may still appear on `ped` from an earlier request.
fn in_flight(ped: Guid, item: u32) -> bool {
    let state = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    state.queue.in_flight(ped, item, state.tick)
}

fn take_rejected(ped: Guid) -> usize {
    QUEUE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .queue
        .take_rejected(ped)
}

/// Cancels any pending queued clothing items for `ped` (on retire or model swap).
pub(crate) fn cancel_ped(ped: Guid) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).queue.cancel_ped(ped);
}

/// Clears all pending queued clothing items (on disconnect or purge).
pub(crate) fn clear_queue() {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    q.queue.clear();
}

struct GameMetaPedOps<'a> {
    m: &'a Mod,
    base: usize,
}

impl queue::MetaPedOps for GameMetaPedOps<'_> {
    fn is_local_player(&mut self, ped: Guid) -> bool {
        game::player_ped(self.m) == Some(ped)
    }

    fn is_active_puppet(&mut self, ped: Guid, expected_model: u64) -> bool {
        crate::puppets::is_active_ped_puppet(ped, expected_model)
    }

    fn is_ped_live(&mut self, ped: Guid) -> bool {
        crate::world::existence(self.m, ped) == Some(true)
    }

    fn ped_model(&mut self, ped: Guid) -> Option<u64> {
        crate::world::model_of(self.m, ped)
    }

    fn put_on(&mut self, ped: Guid, item: u32, keyed: Option<(u32, u32)>) -> bool {
        let Some(object) = ped_object(self.base, ped) else { return false };
        put_on(self.base, object, item, keyed)
    }
}

/// Advances the paced clothing apply queue by at most one `PUT_ON` call this tick.
pub(crate) fn step_queue(m: &Mod) {
    let mut state = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    state.tick = state.tick.saturating_add(1);
    if state.queue.is_empty() {
        return;
    }
    let Some(base) = base() else {
        state.queue.clear();
        return;
    };
    let tick = state.tick;
    let mut ops = GameMetaPedOps { m, base };
    let _ = state.queue.step(tick, &mut ops);
}

/// What a puppet was last dressed in.
#[derive(Debug, Default)]
pub struct Dressed {
    ped: Option<Guid>,
    items: Vec<u32>,
    checked: Option<Instant>,
    said: Option<Instant>,
    tries: u32,
    ready: Option<Instant>,
    // Includes pending requests: asynchronous additions may complete after a
    // wardrobe change. Previously managed items stay tracked until confirmed off.
    managed: Vec<u32>,
    verified: usize,
    variants: Vec<(u32,u32)>,
    variant_verified: usize,
    variant_attempts: Vec<(u32,u8)>,
    hat: hat::Replica,
}

impl Dressed {
    /// How many items it was dressed in.
    pub fn count(&self) -> usize {
        self.verified
    }
}

/// Dresses `ped` in `items`, and takes off what it was given before that
/// its player no longer wears.
pub fn dress(m: &Mod, dressed: &mut Dressed, ped: Guid, model:u64, items: &[u32], variants: &[(u32,u32)]) {
    let now = Instant::now();
    if dressed.ped != Some(ped) {
        if let Some(old) = dressed.ped {
            cancel_ped(old);
        }
        let bare = dressed.hat.bare;
        dressed.clear_hat(m);
        *dressed = Dressed { ped: Some(ped), ready: Some(now + Duration::from_secs(1)), ..Default::default() };
        dressed.hat.bare = bare;
    }
    let same = dressed.items == items && dressed.variants == variants;
    let verifying = dressed.hat.due(now);
    if !same {
        reconcile_queue(&mut QUEUE.lock().unwrap_or_else(|e| e.into_inner()).queue, ped, items, variants);
    }
    let full = check_due(now, dressed.ready, same, dressed.checked);
    if !full && (!verifying || dressed.ready.is_some_and(|at| now < at)) { return; }
    let Some(base) = base() else { return };
    if ped_object(base, ped).is_none() { return; }
    if !same {
        dressed.variant_attempts.clear();
        dressed.tries = 0;
        dressed.said = None;
    }
    dressed.hat.sync(m, ped, model, &dressed.items, now);
    if !full { return; } // a prop retry must not advance clothing queues or variant budgets
    dressed.checked = Some(now);
    let waiting = dressed.hat.waiting;
    let mut put = 0;
    let mut on = 0;
    let mut unknown = 0;
    let mut rejected = take_rejected(ped);
    let read_variants = !variants.is_empty() && crate::world::model_of(m,ped) == Some(model);
    let observed = if read_variants { active_variants(ped,items) } else { None };
    let mut variant_on = 0;
    let mut variant_put = 0;
    for &item in items.iter().take(MOST) {
        let wanted = if read_variants { wanted_variant(item, variants) } else { None };
        let current = observed.as_ref().and_then(|pairs| wanted_variant(item,pairs));
        let mut track_managed = true;
        match wearing(m, ped, item) {
            Some(true) => {
                on += 1;
                if let Some(v) = wanted {
                    if current == Some(v) {
                        variant_on += 1;
                        dressed.variant_attempts.retain(|&(i,_)| i != item);
                    } else if current.is_some() && has_variant_attempt(&dressed.variant_attempts, item) {
                        if let Some(ctx) = variant_context(ped, item, v) {
                            match enqueue_put_on(ped, model, item, Some((ctx, v))) {
                                queue::EnqueueResult::Queued => {
                                    reserve_variant_attempt(&mut dressed.variant_attempts, item);
                                    variant_put += 1;
                                }
                                queue::EnqueueResult::Duplicate
                                | queue::EnqueueResult::PedLimitReached
                                | queue::EnqueueResult::GlobalLimitReached => {}
                                queue::EnqueueResult::Invalid => {
                                    reserve_variant_attempt(&mut dressed.variant_attempts, item);
                                    rejected += 1;
                                }
                            }
                        } else {
                            reserve_variant_attempt(&mut dressed.variant_attempts, item);
                            rejected += 1;
                        }
                    }
                }
            }
            Some(false) => {
                // No portable colour key does not imply context zero. Resolve
                // the normal base key in this replica's model context; do not
                // advertise this fallback as an exact match to the owner.
                let keyed = wanted.and_then(|v| variant_context(ped,item,v).map(|ctx|(ctx,v)));
                let context_default = (keyed.is_none() && crate::world::model_of(m,ped)==Some(model))
                    .then(|| variant_context(ped,item,BASE_VARIANT)).flatten().map(|ctx|(ctx,BASE_VARIANT));
                match enqueue_put_on(ped, model, item, keyed.or(context_default)) {
                    queue::EnqueueResult::Queued => {
                        put += 1;
                        if keyed.is_some() { variant_put += 1; }
                    }
                    queue::EnqueueResult::Duplicate => {}
                    queue::EnqueueResult::PedLimitReached | queue::EnqueueResult::GlobalLimitReached => {
                        track_managed = false;
                    }
                    queue::EnqueueResult::Invalid => {
                        rejected += 1;
                        track_managed = false;
                    }
                }
            }
            None => { unknown += 1; continue; }
        }
        if track_managed && !dressed.managed.contains(&item) && dressed.managed.len() < MOST * 2 {
            dressed.managed.push(item);
        }
    }
    // Only remove old managed items once replacement items are confirmed on.
    // Never blindly strip a ped or touch a component with an unreadable status.
    if on == items.len() {
        if !items.is_empty() {
            if let Some(slots) = worn_slots(m, ped) {
                for old in displaced(&slots, items) {
                    if waiting != Some(old) && !dressed.managed.contains(&old) && wearing(m, ped, old) == Some(true) {
                        m.call(n::_REMOVE_CLOTHING_ITEM_FROM_PED, &Args::new().guid(ped).hash(old));
                    }
                }
            }
        }
        dressed.managed.retain(|&old| {
            if waiting == Some(old) || items.contains(&old) { return true; }
            match wearing(m, ped, old) {
                Some(true) => {
                    m.call(n::_REMOVE_CLOTHING_ITEM_FROM_PED, &Args::new().guid(ped).hash(old));
                    true // confirm on the next pass
                }
                // Not on yet, but a request may still land: keep it tracked so
                // a later pass takes it off.
                Some(false) => in_flight(ped, old),
                None => true,
            }
        });
    }
    if !same || dressed.verified != on || (rejected > 0 && dressed.tries < 6) || (on != items.len() && dressed.tries < 6
        && dressed.said.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(10))) {
        dressed.tries += 1;
        dressed.said = Some(now);
        crate::stats::event(format!("ev=outfit_dressed want={} verified={on} requested={put} unknown={unknown} rejected={rejected}", items.len()));
        m.log(&format!("outfit: verified {on}/{} before apply; requested {put}, unreadable {unknown}, rejected {rejected}", items.len()));
    }
    if !variants.is_empty() && (!same || dressed.variant_verified != variant_on || variant_put > 0 || (rejected > 0 && dressed.tries < 6)) {
        crate::stats::event(format!("ev=outfit_variants want={} verified={variant_on} requested={variant_put} readable={} rejected={rejected}", variants.len(), observed.is_some()));
    }
    dressed.variants.clear();
    dressed.variants.extend_from_slice(variants);
    dressed.variant_verified = variant_on;
    dressed.verified = on;
    dressed.items = items.to_vec();
}

/// An unmanaged item may be displaced only by a verified wanted piece in
/// the same concrete slot. Leave whole-outfit, unknown and ambiguous slots alone.
fn displaced(visible: &[(u32, u32)], wanted: &[u32]) -> Vec<u32> {
    if wanted.is_empty() || !wanted.iter().all(|w| visible.iter().any(|(_, id)| id == w)) { return Vec::new(); }
    visible.iter().filter_map(|&(slot, old)| {
        if slot == 0 || slot == 1472235420 || wanted.contains(&old) || visible.iter().filter(|(_, id)| *id == old).count() != 1 { return None; }
        let matching = visible.iter().filter(|(s,id)| *s == slot && wanted.contains(id)).count();
        (matching == 1).then_some(old)
    }).collect()
}

fn has_variant_attempt(budget: &[(u32, u8)], item: u32) -> bool {
    budget.iter().find(|(id, _)| *id == item).is_none_or(|(_, used)| *used < 4)
}

/// Bound retries per garment and unchanged appearance snapshot; a confirmed
/// match clears its budget, allowing later genuine drift to be repaired.
fn reserve_variant_attempt(budget:&mut Vec<(u32,u8)>, item:u32) -> bool {
    if let Some((_, used)) = budget.iter_mut().find(|(id,_)| *id == item) {
        if *used >= 4 { return false; }
        *used += 1;
    } else { budget.push((item,1)); }
    true
}

fn wanted_variant(item:u32, pairs:&[(u32,u32)]) -> Option<u32> {
    if item == 0 || pairs.len() > MOST { return None; }
    let mut matches = pairs.iter().filter(|(id,_)| *id == item);
    let &(_, v) = matches.next()?;
    (v != 0 && matches.next().is_none()).then_some(v)
}

fn check_due(now: Instant, ready: Option<Instant>, same: bool, checked: Option<Instant>) -> bool {
    ready.is_none_or(|at| now >= at)
        && (!same || checked.is_none_or(|at| now.saturating_duration_since(at) >= AGAIN))
}

#[derive(Default)]
struct Capture {
    hat: hat::Watch,
    last: Option<Vec<u32>>,
    keys: Vec<(u32,u32)>,
    preset: Option<u32>,
    model: Option<u64>,
    empty_seen: bool,
    off_evidence: Vec<u32>,
    sampled_ped: Option<Guid>,
}

impl Capture {
    fn model_ready(&mut self, model: u64) -> bool {
        if model == 0 { return false; }
        let previous = self.model.replace(model);
        if previous.is_some_and(|old| old != model) {
            // Let streaming settle and the state datagram advertise this model
            // before sending the next authoritative outfit (even if identical).
            self.last = None;
            self.keys.clear();
            self.off_evidence.clear();
            self.preset=None;
            self.empty_seen = false;
            return false;
        }
        true
    }

    fn observe(&mut self, sample: Option<Vec<u32>>) -> Option<Vec<u32>> {
        let Some(items) = sample else { self.empty_seen = false; return None; };
        // Inventories can report a transient empty wardrobe during streaming.
        if items.is_empty() && !self.empty_seen { self.empty_seen = true; return None; }
        self.empty_seen = items.is_empty();
        if self.last.as_ref() == Some(&items) { return None; }
        self.last = Some(items.clone());
        Some(items)
    }
}
/// No rig/version is carried in protocol 11 Look. After observing a model
/// transition, don't dress the replacement with a snapshot from its predecessor.
#[derive(Debug, Default)]
pub struct LookEpoch { model: Option<u64>, after: Option<Instant> }

impl LookEpoch {
    pub fn allows(&mut self, model: u64, state_arrived: Instant, received: Option<Instant>) -> bool {
        if self.model.replace(model).is_some_and(|old| old != model) { self.after = Some(state_arrived); }
        self.after.is_none_or(|cutoff| received.is_some_and(|at| at >= cutoff))
    }
}

/// Our player's clothes, to send when they change.
static SENT: LazyLock<Mutex<(Option<Instant>, Capture)>> =
    LazyLock::new(|| Mutex::new((None, Capture::default())));

pub fn reset() {
    *SENT.lock().unwrap_or_else(|e| e.into_inner()) = (None, Capture::default());
    clear_queue();
}

impl Capture {
    /// Missing keys are observations we couldn't make, never a reset to base.
    /// Removed items and previous models, however, must not keep stale keys.
    fn sampled(&mut self, sample: Option<Vec<u32>>, variants: Option<Vec<(u32,u32)>>)
        -> Option<(Vec<u32>,Vec<(u32,u32)>)> {
        let membership = self.observe(sample.clone()).is_some();
        let items = sample?;
        if self.last.as_ref() != Some(&items) { return None; }
        let old = self.keys.clone();
        self.keys.retain(|(item,_)| items.contains(item));
        for (item,variant) in variants.into_iter().flatten() {
            if variant == 0 || !items.contains(&item) { continue; }
            self.keys.retain(|p| p.0 != item);
            self.keys.push((item,variant));
        }
        self.keys.sort_unstable();
        (membership || old != self.keys).then(|| (items,self.keys.clone()))
    }
}

/// Only a positive native "not worn" for the exact previously advertised ID
/// can revoke it. Two consecutive samples protect transient stream-out. This
/// also works without an inventory when the renderer reported zero accessories.
fn merge_sources(inv:Option<Vec<u32>>, render:Option<&[u32]>, last:Option<&[u32]>,
    prior_off:&[u32], mut wearing_now: impl FnMut(u32)->Option<bool>)
    -> (Option<Vec<u32>>,Vec<u32>) {
    let previous=last.unwrap_or_default();
    if inv.is_none() && (render.is_none() || (previous.is_empty() && render.is_some_and(|r|r.is_empty()))) {
        return (None,Vec::new());
    }
    let mut items=inv.unwrap_or_default();
    if let Some(ids)=render {
        let mut seen=items.clone();
        seen.extend_from_slice(ids);
        seen.sort_unstable(); seen.dedup();
        if seen.len()<=WIRE_ITEMS {
            items=seen;
        } else if items.is_empty() {
            // Only the renderer knows these clothes, and not all fit: a part
            // of them would read as the whole look.
            return (None,Vec::new());
        }
        // Else what is drawn (skin, hair and body pieces too) does not fit,
        // and the wardrobe's own list stands: the look is still sent.
    }
    let mut off=Vec::new();
    for &old in previous {
        if items.contains(&old) {continue;}
        match wearing_now(old) {
            Some(false) => {
                off.push(old);
                if !prior_off.contains(&old) {items.push(old);}
            }
            _ => items.push(old),
        }
    }
    items.sort_unstable(); items.dedup();
    // Too many to send: what was seen off is kept, so that the next look, seeing
    // it off again, drops it and fits. Forgotten, every look after failed alike.
    if items.len()>WIRE_ITEMS {return (None,off);}
    (Some(items),off)
}

fn confirmed_render(records: Vec<(u32,Option<u32>)>, mut wearing_now: impl FnMut(u32)->Option<bool>)
    -> Option<(Vec<u32>,Vec<(u32,u32)>)> {
    let mut members = Vec::with_capacity(records.len());
    let mut variants = Vec::with_capacity(records.len());
    for (id, key) in records {
        if !wearing_now(id)? { continue; }
        members.push(id);
        if let Some(key) = key { variants.push((id,key)); }
    }
    Some((members,variants))
}


fn wire_look_variants(
    model: u64,
    mut pairs: Vec<(u32, u32)>,
    preset: Option<u32>,
) -> Option<larp_net::proto::LookVariants> {
    pairs.sort_unstable();
    if pairs.len() > WIRE_VARIANT_PAIRS {
        // The normal colour is what a garment is given without a key.
        pairs.retain(|p| p.1 != BASE_VARIANT);
    }
    pairs.truncate(WIRE_VARIANT_PAIRS);
    (!pairs.is_empty() || preset.is_some())
        .then_some(larp_net::proto::LookVariants { model, pairs, preset, knocked_off: vec![] })
}

pub fn changed(m: &Mod) -> Option<(Vec<u32>,Option<larp_net::proto::LookVariants>)> {
    let mut sent = SENT.lock().unwrap_or_else(|e| e.into_inner());
    if !sent.1.hat.due() { return None; }
    let Some((ped, model)) = crate::things::player(m)
        .and_then(|p| crate::world::model_of(m,p).map(|md| (p,md)))
        .filter(|&(_,md)| sent.1.model_ready(md)) else {
        sent.1.hat.reset();
        sent.1.off_evidence.clear(); sent.1.sampled_ped=None; sent.0=None; return None;
    };
    let (fresh, back) = sent.1.hat.poll(m, ped, model);
    if !fresh && !back && sent.0.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) { return None; }
    sent.0 = Some(Instant::now());
    let mut inv = worn(m,ped);
    let inv_items = inv.as_ref().map(Vec::len);
    // Visible membership and exact colour are separate observations. Read
    // both from one bounded locked pass so they refer to the same records.
    let captured = variants::ordinary_records(ped,None)
        .and_then(|records| confirmed_render(records, |item| wearing(m,ped,item)));
    // A cut may be visible before it appears in the inventory.
    // On large looks merge_sources falls back to inventory alone, so keep
    // confirmed cuts alongside it if they fit within the legacy limit.
    if let (Some(items), Some((drawn, _))) = (&mut inv, &captured) {
        barber::include_worn(model, items, drawn);
    }
    let prior_off = if sent.1.sampled_ped==Some(ped) { &sent.1.off_evidence[..] } else { &[] };
    let (mut sample,off)=merge_sources(inv,captured.as_ref().map(|(ids,_)| ids.as_slice()),sent.1.last.as_deref(),prior_off,|id| variants::checked_wearing(ped,model,id));
    let drawn = captured.as_ref().map(|(ids,_)| ids.len());

    let preset_read = variants::active_preset(ped);
    // Discard transition samples instead of pairing one rig's keys with another.
    if game::player_ped(m) != Some(ped) || crate::world::model_of(m,ped) != Some(model) {
        sent.1.hat.reset();
        sent.1.off_evidence.clear(); sent.1.sampled_ped=None; return None;
    }
    let capture = &mut sent.1;
    if !capture.hat.apply(back, captured.as_ref().map(|(ids,_)| ids.as_slice()),
        capture.last.as_deref().unwrap_or_default(), &mut sample, |id| wearing(m,ped,id)) { return None; }
    let variants = captured.map(|(_,pairs)| pairs);
    let absent = capture.hat.absent;
    if absent.is_some() { capture.empty_seen = true; }
    sent.1.off_evidence=off;
    sent.1.sampled_ped=Some(ped);
    // Others see us in whatever we wore last, or in the model's own clothes:
    // without this nothing said so.
    if sample.is_none() || variants.is_none() {
        static SAID: Mutex<Option<Instant>> = Mutex::new(None);
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            *said = Some(Instant::now());
            crate::stats::event(format!("ev=outfit_unread look={} inventory={} drawn={} sent_before={} model={model:x}",
                u8::from(sample.is_some()), inv_items.map_or(-1, |n| n as i32), drawn.map_or(-1, |n| n as i32), u8::from(sent.1.last.is_some())));
        }
    }
    let previous=sent.1.preset;
    if let Some(current)=preset_read { sent.1.preset=current; }
    let preset=sent.1.preset;
    let (items,pairs)=sent.1.sampled(sample,variants).or_else(|| {
        (preset!=previous).then(|| (sent.1.last.clone().unwrap_or_default(),sent.1.keys.clone()))
    })?;
    let mut wire = wire_look_variants(model, pairs, preset);
    if let Some(id) = absent.filter(|id| !items.contains(id)) {
        wire.get_or_insert_with(|| larp_net::proto::LookVariants {
            model, pairs: vec![], preset, knocked_off: vec![],
        }).knocked_off.push(id);
    }
    crate::stats::event(format!("ev=outfit_read items={} variants={} preset={:08x} model={model:x} build_ok=1", items.len(),wire.as_ref().map_or(0, |v| v.pairs.len()),preset.unwrap_or(0)));
    Some((items, wire))
}

/// `mod sixm outfit [player id]` takes a read-only snapshot, not a restyle.
pub fn report(m: &Mod, id: Option<u32>) -> String {
    if base().is_none() {
        return "appearance cannot be read on this game build".into();
    }
    let p = match id {
        Some(id) => crate::puppets::appearance_replica(m, id),
        None => game::player_ped(m),
    };
    let Some(p) = p else { return "player character is not loaded here".into(); };
    let show_key = |key: Option<u32>| key.map_or_else(|| "absent".to_owned(), |v| format!("{v:08x}"));
    let hair = match variants::hair::hair_keys(p) {
        Some(k) => format!("primary={} fallback={} chosen={}", show_key(k.primary), show_key(k.fallback), show_key(k.effective())),
        None => "unavailable".into(),
    };
    let items = worn(m, p).map_or_else(|| "unavailable".to_owned(), |ids| {
        if ids.is_empty() { return "none".into(); }
        ids.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" ")
    });
    let model = crate::world::model_of(m, p).map_or_else(|| "unknown".to_owned(), |v| format!("{v:016x}"));
    let who = id.map_or_else(|| "owner".to_owned(), |n| format!("replica#{n}"));
    let rendered = variants::ordinary_render_items(p).map_or_else(|| "unavailable".to_owned(), |ids| {
        if ids.is_empty() { return "none".into(); }
        ids.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" ")
    });
    format!("{who} model={model}; hair {hair}; inventory {items}; rendered wearables {rendered}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spawned_models_can_wear_garments_without_inventory_entries() {
        let visible=[7,8];
        assert_eq!(merge_sources(Some(vec![]),Some(&visible),None,&[],|_|None).0,Some(vec![7,8]));
        assert_eq!(merge_sources(None,Some(&visible),Some(&[10]),&[],|_|None).0,Some(vec![7,8,10]));
        assert_eq!(merge_sources(Some(vec![8]),None,Some(&[10]),&[],|_|None).0,Some(vec![8,10]));
        assert_eq!(merge_sources(None,None,Some(&[10]),&[10],|_|Some(false)),(None,vec![]));
        let full: Vec<u32>=(1..=WIRE_ITEMS as u32).collect();
        assert_eq!(merge_sources(Some(full.clone()),Some(&[100]),None,&[],|_|None).0,Some(full));
    }
    /// A story character is drawn from some 48 pieces but wears 7 garments:
    /// those are sent, with their colours, rather than nothing at all.
    #[test]
    fn a_character_drawn_from_more_pieces_than_fit_still_sends_their_clothes() {
        let wardrobe: Vec<u32>=(1..=7).collect();
        let drawn: Vec<u32>=(1..=48).collect();
        let (look,off)=merge_sources(Some(wardrobe.clone()),Some(&drawn),None,&[],|_|None);
        assert_eq!((look.as_ref(),off.len()),(Some(&wardrobe),0));
        let mut sent=Capture::default();
        let keys: Vec<(u32,u32)>=drawn.iter().map(|&i|(i,1000+i)).collect();
        let (items,pairs)=sent.sampled(look,Some(keys)).expect("sent");
        assert_eq!(items,wardrobe);
        assert_eq!(pairs,wardrobe.iter().map(|&i|(i,1000+i)).collect::<Vec<_>>());
        // A garment of the last look that is still worn is kept beside them.
        assert!(merge_sources(Some(wardrobe.clone()),Some(&drawn),Some(&[40]),&[],|_|Some(true)).0.unwrap().contains(&40));
        // Known only from what is drawn, and too many: nothing, as before.
        assert_eq!(merge_sources(Some(vec![]),Some(&drawn),None,&[],|_|None).0,None);
        assert_eq!(merge_sources(None,Some(&drawn),Some(&[3]),&[],|_|None).0,None);
    }
    #[test]
    fn visible_equipment_survives_an_unknown_named_variant() {
        let records = vec![(7,None),(8,Some(4)),(9,Some(3))];
        let (ids, pairs) = confirmed_render(records, |id|Some(id!=9)).unwrap();
        assert_eq!(ids,vec![7,8]);
        let mut c=Capture::default();
        assert_eq!(c.sampled(Some(ids), Some(pairs)), Some((vec![7,8],vec![(8,4)])));
        assert!(confirmed_render(vec![(7,None)], |_|None).is_none());
    }
    #[test]
    fn last_render_only_accessory_can_be_removed_without_stripping_unknown_items() {
        let previous=Some(&[7,9][..]);
        let (first,off)=merge_sources(None,Some(&[]),previous,&[],|id|(id==7).then_some(false));
        assert_eq!((first,off.as_slice()),(Some(vec![7,9]),&[7][..]));
        let (second,_)=merge_sources(None,Some(&[]),previous,&off,|id|(id==7).then_some(false));
        assert_eq!(second,Some(vec![9]));
        assert_eq!(merge_sources(None,Some(&[]),Some(&[7]),&off,|_|Some(false)).0,Some(vec![]));
        assert_eq!(merge_sources(None,Some(&[]),previous,&off,|_|None),(Some(vec![7,9]),vec![]));
        assert_eq!(merge_sources(None,Some(&[7]),Some(&[7]),&off,|_|panic!()),(Some(vec![7]),vec![]));
    }
    /// A whole other outfit with both too many to send together: the old one is
    /// dropped on the second look, not held on to for good.
    #[test]
    fn a_big_change_of_clothes_settles_on_the_new_ones() {
        let old: Vec<u32>=(1..=30).collect();
        let new: Vec<u32>=(101..=107).collect();
        let (first,off)=merge_sources(Some(new.clone()),None,Some(&old),&[],|_|Some(false));
        assert_eq!((first,off.as_slice()),(None,&old[..]));
        assert_eq!(merge_sources(Some(new.clone()),None,Some(&old),&off,|_|Some(false)).0,Some(new));
    }
    #[test]
    fn colours_worth_saying_come_before_normal_ones() {
        let pairs: Vec<(u32,u32)>=(1..=40).map(|i|(i,if i<=38 {BASE_VARIANT} else {i})).collect();
        assert_eq!(wire_look_variants(1,pairs,None).unwrap().pairs,vec![(39,39),(40,40)]);
        let few=vec![(1,BASE_VARIANT),(2,7)];
        assert_eq!(wire_look_variants(1,few.clone(),None).unwrap().pairs,few);
    }
    #[test]
    fn repeated_readback_mismatch_does_not_requeue_forever() {
        let mut budget = Vec::new();
        for _ in 0..4 { assert!(reserve_variant_attempt(&mut budget, 7)); }
        assert!(!reserve_variant_attempt(&mut budget, 7));
        assert!(reserve_variant_attempt(&mut budget, 9));
    }
    #[test]
    fn reject_missing_duplicate_and_zero_variant_keys() {
        assert_eq!(wanted_variant(1,&[(1,5),(2,9)]),Some(5));
        assert_eq!(wanted_variant(1,&[(1,5),(1,6)]),None);
        assert_eq!(wanted_variant(1,&[(1,0)]),None);
        assert_eq!(wanted_variant(1,&[(2,5)]),None);
    }
    #[test]
    fn unmanaged_visible_garment_requires_a_worn_replacement_in_the_same_slot() {
        let visible = [(7,10),(7,11),(8,12),(0,13),(1472235420,14)];
        assert_eq!(displaced(&visible,&[11]), vec![10]);
        assert!(displaced(&visible,&[]).is_empty());
        assert!(displaced(&visible,&[11,99]).is_empty());
        assert!(displaced(&visible,&[10,11]).is_empty());
    }
    #[test]
    fn capture_resends_variant_only_change_and_preserves_unknown_samples() {
        let mut c=Capture::default();
        assert!(c.model_ready(1));
        assert_eq!(c.sampled(Some(vec![1,2]),Some(vec![(1,3)])),Some((vec![1,2],vec![(1,3)])));
        assert_eq!(c.sampled(Some(vec![1,2]),None),None);
        assert_eq!(c.sampled(Some(vec![1,2]),Some(vec![(1,4)])),Some((vec![1,2],vec![(1,4)])));
        assert_eq!(c.sampled(None,None),None);
        assert_eq!(c.sampled(Some(vec![2]),None),Some((vec![2],vec![])));
        assert!(!c.model_ready(2)); assert!(c.keys.is_empty());
    }

    #[test]
    fn unreadable_or_one_empty_sample_never_replaces_known_clothing() {
        let mut c = Capture::default();
        assert_eq!(c.observe(Some(vec![5, 8])), Some(vec![5, 8]));
        assert_eq!(c.observe(Some(vec![])), None);
        assert_eq!(c.observe(None), None);
        assert_eq!(c.observe(Some(vec![])), None);
        assert_eq!(c.observe(Some(vec![5, 8])), None);
        assert_eq!(c.observe(Some(vec![])), None);
        assert_eq!(c.observe(Some(vec![])), Some(vec![]));
        assert_eq!(c.observe(Some(vec![])), None);
    }
    #[test]
    fn model_change_requires_fresh_look_and_resends_even_identical_clothing() {
        let now = Instant::now();
        let later = now + AGAIN;
        let mut epoch = LookEpoch::default();
        assert!(epoch.allows(1, now, Some(now)));
        assert!(!epoch.allows(2, later, Some(now)));
        assert!(!epoch.allows(2, later, None));
        assert!(epoch.allows(2, later, Some(later)));
        let mut c = Capture::default();
        assert!(c.model_ready(1));
        assert!(c.observe(Some(vec![7])).is_some());
        assert!(!c.model_ready(2));
        assert!(c.model_ready(2));
        assert_eq!(c.observe(Some(vec![7])), Some(vec![7]));
    }
    #[test]
    fn new_ped_waits_even_when_nonempty_outfit_arrived_early() {
        let now = Instant::now();
        let ready = now + Duration::from_secs(1);
        assert!(!check_due(now, Some(ready), false, None));
        assert!(check_due(ready, Some(ready), false, None));
        assert!(!check_due(ready, Some(ready), true, Some(ready)));
        assert!(check_due(ready + AGAIN, Some(ready), true, Some(ready)));
    }

    /// A live puppet of `model` that takes every item, recording what went on.
    struct Wears(u64, Vec<(Guid, u32, Option<(u32,u32)>)>);
    impl queue::MetaPedOps for Wears {
        fn is_local_player(&mut self, _: Guid) -> bool { false }
        fn is_active_puppet(&mut self, _: Guid, model: u64) -> bool { model == self.0 }
        fn is_ped_live(&mut self, _: Guid) -> bool { true }
        fn ped_model(&mut self, _: Guid) -> Option<u64> { Some(self.0) }
        fn put_on(&mut self, ped: Guid, item: u32, keyed: Option<(u32,u32)>) -> bool { self.1.push((ped, item, keyed)); true }
    }
    #[test]
    fn queued_outfit_replaced_by_an_empty_one_never_goes_on_and_keeps_its_pacing() {
        let model = 0x2_0000_0042u64;
        let (ped, other) = (Guid { low: 1, high: 7 }, Guid { low: 1, high: 8 });
        let mut q = queue::MetaPedItemQueue::default();
        let mut ops = Wears(model, Vec::new());
        for item in 1..=5 { assert_eq!(q.enqueue(ped, model, item, None), queue::EnqueueResult::Queued); }
        assert_eq!(q.enqueue(other, model, 9, None), queue::EnqueueResult::Queued);
        // Tick 1: item 1 goes on and the ped's cooldown runs to tick 5.
        assert_eq!(q.step(1, &mut ops).map(|s| (s.ped, s.item)), Some((ped, 1)));
        // The look is replaced by an empty one: the four still queued are dropped.
        assert_eq!(reconcile_queue(&mut q, ped, &[], &[]), 4);
        assert_eq!(q.pending_for_ped(ped), 0);
        assert_eq!(q.pending_for_ped(other), 1);
        // The committed item can still land, so it stays tracked until it is taken off.
        assert!(q.in_flight(ped, 1, 2));
        assert!(!q.in_flight(ped, 2, 2));
        assert!(!q.in_flight(ped, 1, 1 + queue::LANDING_TICKS));
        // Pacing is not reset: the next item waits out the cooldown from tick 1.
        assert_eq!(q.enqueue(ped, model, 20, None), queue::EnqueueResult::Queued);
        assert_eq!(q.step(2, &mut ops).map(|s| (s.ped, s.item)), Some((other, 9)));
        assert_eq!(q.step(3, &mut ops), None);
        assert_eq!(q.step(4, &mut ops), None);
        assert_eq!(q.step(5, &mut ops).map(|s| (s.ped, s.item)), Some((ped, 20)));
        assert_eq!(ops.1, vec![(ped, 1, None), (other, 9, None), (ped, 20, None)]);
    }
    #[test]
    fn look_change_drops_queued_colour_keys_the_new_look_does_not_want() {
        let model = 0x2_0000_0042u64;
        let ped = Guid { low: 1, high: 9 };
        let mut q = queue::MetaPedItemQueue::default();
        for (item, keyed) in [(7, Some((3, 0x70))), (8, Some((3, BASE_VARIANT))), (9, None), (10, Some((3, 0xa0)))] {
            assert_eq!(q.enqueue(ped, model, item, keyed), queue::EnqueueResult::Queued);
        }
        // 7 now wants another colour, 8 and 9 no key, 10 is gone.
        let (items, variants) = ([7, 8, 9], [(7, 0x71)]);
        assert_eq!(reconcile_queue(&mut q, ped, &items, &variants), 2);
        assert_eq!(q.pending_for_ped(ped), 2);
        assert!(!q.in_flight(ped, 7, 0) && !q.in_flight(ped, 10, 0));
        assert_eq!(q.enqueue(ped, model, 7, Some((3, 0x71))), queue::EnqueueResult::Queued);
        // The same look again drops nothing.
        assert_eq!(reconcile_queue(&mut q, ped, &items, &variants), 0);
        assert_eq!(q.pending_for_ped(ped), 3);
    }

    /// What an older client does with a look: it inspects at most 32 items and
    /// takes the old clothes off only once every listed item is confirmed on.
    fn legacy_takes_old_clothes_off(items: &[u32]) -> bool {
        items.len() <= 32
    }

    #[test]
    fn a_large_look_never_strands_a_legacy_client_on_the_old_one() {
        let old: Vec<u32> = (100..110).collect();
        // The wardrobe grows to 40 items: over the wire limit, nothing is sent
        // and the old look stands for every client (main's behaviour).
        let large: Vec<u32> = (1..=40).collect();
        let (sent, _) = merge_sources(Some(large), None, Some(&old), &[], |_| Some(false));
        assert_eq!(sent, None, "a look a legacy client could never confirm went out");
        // A look within the limit replaces it. Its first send also lists the old
        // items once, as evidence they came off (still within the limit); the
        // next is the new look alone. Every list sent fits an older client.
        let fits: Vec<u32> = (1..=20).collect();
        let (first, off) = merge_sources(Some(fits.clone()), None, Some(&old), &[], |_| Some(false));
        let first = first.expect("a look within the limit is sent");
        assert_eq!(off, old);
        assert!(first.len() <= WIRE_ITEMS && legacy_takes_old_clothes_off(&first));
        let (second, _) = merge_sources(Some(fits.clone()), None, Some(&first), &old, |_| Some(false));
        let second = second.expect("the new look alone");
        assert_eq!(second, fits);
        assert!(legacy_takes_old_clothes_off(&second));
    }

    #[test]
    fn a_full_wire_look_reaches_a_thirty_two_cap_reader_with_preset_intact() {
        let model = 0x2_0000_0042u64;
        let items: Vec<u32> = (1..=WIRE_ITEMS as u32).collect();
        let pairs: Vec<(u32, u32)> = (1..=WIRE_ITEMS as u32).map(|i| (i, 1000 + i)).collect();
        let preset = Some(0x55aa_1234);

        let mut capture = Capture::default();
        assert!(capture.model_ready(model));
        let (captured_items, captured_pairs) = capture
            .sampled(Some(items.clone()), Some(pairs))
            .expect("32-item outfit captured");
        assert_eq!(captured_items.len(), WIRE_ITEMS);
        assert_eq!(captured_pairs.len(), WIRE_ITEMS);

        let wire = wire_look_variants(model, captured_pairs, preset).expect("wire variants");
        assert_eq!(wire.pairs.len(), WIRE_VARIANT_PAIRS);
        assert_eq!(wire.preset, preset);

        check_relay([(captured_items, wire)]);
    }

    // Relay successive changes through a real server and a second client.
    pub(super) fn check_relay(looks: impl IntoIterator<Item = (Vec<u32>, larp_net::proto::LookVariants)>) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = larp_net::server::ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_players: 4,
            ..Default::default()
        };
        let server = rt
            .block_on(larp_net::server::start(options, |_| {}))
            .unwrap();
        let addr = server.addr.to_string();
        let sender =
            larp_net::Client::connect(&addr, "Sender", larp_net::Identity::generate().unwrap())
                .unwrap();
        let observer =
            larp_net::Client::connect(&addr, "Observer", larp_net::Identity::generate().unwrap())
                .unwrap();
        let wait_until = Instant::now() + Duration::from_secs(10);
        let sender_id = loop {
            if let Some(id) = sender.view().id && observer.view().players.contains_key(&id) {
                break id;
            }
            assert!(Instant::now() < wait_until, "clients did not join in time");
            std::thread::sleep(Duration::from_millis(10));
        };
        for (items, wire) in looks {
            sender.look_with_variants(items.clone(), Some(wire.clone()));
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let v = observer.view();
                if v.looks.get(&sender_id) == Some(&items)
                    && v.look_variants.get(&sender_id) == Some(&wire)
                {
                    break;
                }
                assert!(Instant::now() < deadline, "observer did not receive {items:?} with {wire:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        sender.close();
        observer.close();
        drop(server);
    }
}
