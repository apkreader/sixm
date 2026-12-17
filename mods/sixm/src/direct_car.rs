//! Car copies made by the title's own vehicle-creation queue, which hands the
//! new car back, instead of CREATE_VEHICLE followed by a search of the pool by
//! place and model (the search is what made two requests near one spot
//! ambiguous, and what timed out).
//!
//! `title+0x4ABE250` takes a 0xC0-byte request (the same layout
//! CREATE_VEHICLE's packed arguments use: model +0x00, position +0x20,
//! heading +0x30, ...), three 32-byte callback descriptors and an out status
//! (5: queued), and returns the request id. A descriptor `{0, f, 0, 0}` has
//! the title wrap the plain function `f` itself: success `f(id, vehicle)`
//! (dispatch title+0x2E7E900), failure `f(id)` and a "still wanted" query
//! returning a byte (title+0x6127E0). Facts from the copied IDA database and
//! GotTwoApples' public notes for this build; the code here is our own.
//!
//! The title keeps the callbacks in its queue, so they must outlive this DLL:
//! a reload while a car is on its way would otherwise jump into freed code.
//! They are therefore a few bytes of machine code in memory that is never
//! freed, writing into a ring in that same memory. Nothing in them refers to
//! the DLL. The game tick reads the ring; an answer to a request a reloaded
//! copy of the mod made lands in that copy's ring and is never read (its car
//! is a leftover, as on any reload).

use larp_mod_api::Guid;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
};

const SUBMIT: usize = 0x4ABE250;
const SUBMIT_BYTES: [u8; 16] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x68, 0x08, 0x00, 0x00, 0xC5, 0x78, 0x29, 0xBC];
const SUCCESS_DISPATCH: usize = 0x2E7E900;
const SUCCESS_DISPATCH_BYTES: [u8; 11] = [0x48, 0x8B, 0x01, 0x89, 0xD1, 0x4C, 0x89, 0xC2, 0x48, 0xFF, 0xE0];
const OTHER_DISPATCH: usize = 0x6127E0;
const OTHER_DISPATCH_BYTES: [u8; 8] = [0x48, 0x89, 0xC8, 0x89, 0xD1, 0x48, 0xFF, 0x20];
/// `register(entity, mission, script, 0, owner, 0)`: gives a new entity to a
/// script (its record in the script's entity list), as the completion of
/// CREATE_VEHICLE does (title+0x4AB8FC0) with the request's bytes +0x39 and
/// +0x38 as the flags. The queue itself registers nothing: its caller's
/// callback does, and ours only records, so a car left unregistered was a
/// mission entity of no script that larp's DELETE_VEHICLE refused.
const REGISTER: usize = 0xCB5900;
const REGISTER_BYTES: [u8; 16] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38, 0x48, 0x85, 0xC9, 0x0F];
/// `thread_of(id)`: the script thread object for a thread id.
const THREAD_OF: usize = 0x4F61F30;
const THREAD_OF_BYTES: [u8; 16] = [0x56, 0x48, 0x83, 0xEC, 0x20, 0x85, 0xC9, 0x75, 0x08, 0x31, 0xC0, 0x48, 0x83, 0xC4, 0x20, 0x5E];
/// The global pool `register` takes its record from; it breaks (int3 at
/// title+0xCB5A5B) when the free list is empty, so that is checked first.
const RECORD_POOL: usize = 0x7BC4FD8;
const EMPTY_LIST: u32 = 0x1FFFE;
/// Thread object: state (7: ending), owner object.
const THREAD_STATE: usize = 0x344;
const THREAD_OWNER: usize = 0x378;

/// The thread larp runs our natives as (GET_ID_OF_THIS_THREAD), learnt on
/// the game tick.
static OWNER_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Gives `car` to the script larp runs our natives as, so they may delete it.
fn register(car: usize) -> bool {
    let tid = OWNER_THREAD.load(std::sync::atomic::Ordering::Relaxed);
    if tid == 0 || car == 0 || !crate::pool::matches_code(REGISTER, &REGISTER_BYTES)
        || !crate::pool::matches_code(THREAD_OF, &THREAD_OF_BYTES) { return false; }
    crate::pool::with_native_lock(|base| {
        // SAFETY: entry bytes checked above; every pointer read is checked
        // readable first; the call is what the title's own completion makes.
        unsafe {
            let pool_at = base + RECORD_POOL;
            if !crate::pool::readable(pool_at, 8) { return false; }
            let pool = (pool_at as *const usize).read();
            if !crate::pool::readable(pool, 0x28) { return false; }
            let capacity = ((pool + 0xC) as *const u32).read();
            let used = ((pool + 0x10) as *const u32).read();
            let head = ((pool + 0x20) as *const u64).read() as u32;
            // Keep a margin: the title's own creations take from it too.
            if head == EMPTY_LIST || used.saturating_add(16) >= capacity { return false; }
            let thread_of: extern "system" fn(u32) -> usize = std::mem::transmute(base + THREAD_OF);
            let thread = thread_of(tid);
            if thread == 0 || !crate::pool::readable(thread + THREAD_STATE, 4) || !crate::pool::readable(thread + THREAD_OWNER, 8) { return false; }
            if ((thread + THREAD_STATE) as *const u32).read() == 7 { return false; }
            let owner = ((thread + THREAD_OWNER) as *const usize).read();
            if owner == 0 || !crate::pool::readable(owner, 8) { return false; }
            let f: extern "system" fn(usize, u32, u32, u64, usize, u8) = std::mem::transmute(base + REGISTER);
            f(car, 1, 1, 0, owner, 0);
            true
        }
    }).unwrap_or(false)
}

/// The queue answered "queued" (the request id is real).
const QUEUED: u32 = 5;
/// Refused before it was queued (title+0x4AB8720): for a known model at a
/// sane place, because [`script_cars`] stands at [`MOST_SCRIPT_CARS`].
/// CREATE_VEHICLE asks the same question, so it is refused then as well.
const REFUSED: u32 = 2;
const MOST_SCRIPT_CARS: u32 = 100;
/// Places the copies of traffic and parked cars leave free, for the cars
/// players drive and spawn.
const KEPT_FOR_PLAYERS: u32 = 20;
/// The cars of scripts there are, and the creation manager, whose +0x64
/// counts those on their way.
const CARS_OF_SCRIPTS: usize = 0xA4A_CA50;
const CREATION_MANAGER: usize = 0xA92_2F10;

/// How many cars the title counts against [`MOST_SCRIPT_CARS`].
pub(crate) fn script_cars() -> Option<u32> {
    if !available() { return None; }
    let base = crate::pool::title()?;
    // SAFETY: every read is checked readable first.
    unsafe {
        if !crate::pool::readable(base + CARS_OF_SCRIPTS, 4) || !crate::pool::readable(base + CREATION_MANAGER, 8) { return None; }
        let manager = ((base + CREATION_MANAGER) as *const usize).read();
        if manager == 0 || !crate::pool::readable(manager + 0x64, 4) { return None; }
        Some(((base + CARS_OF_SCRIPTS) as *const u32).read().saturating_add(((manager + 0x64) as *const u32).read()))
    }
}

/// Whether the title's cars of scripts are (all but) used up: what it
/// refuses then is for want of room.
pub(crate) fn full() -> bool {
    script_cars().is_some_and(|n| near_full(n))
}

fn near_full(script_cars: u32) -> bool {
    script_cars >= MOST_SCRIPT_CARS - 3
}

#[test]
fn the_title_is_full_at_its_last_few_cars() {
    assert!(!near_full(80) && !near_full(96));
    assert!(near_full(97) && near_full(100) && near_full(130));
}

// Patrols can draw from the reserve until the title is nearly full.
// Ordinary traffic still leaves the whole reserve for players.
fn leaves_room(script_cars: Option<u32>, patrol: bool) -> bool {
    script_cars.is_none_or(|n| if patrol { !near_full(n) } else { n < MOST_SCRIPT_CARS - KEPT_FOR_PLAYERS })
}

/// Whether a copy of a street or parked car may still be made. Read a few
/// times a second: every waiting copy asks every tick.
pub(crate) fn room_for_street_cars(patrol: bool) -> bool {
    static LAST: Mutex<Option<(Instant, Option<u32>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let count = match *last {
        Some((at, count)) if at.elapsed() < Duration::from_millis(100) => count,
        _ => { let count = script_cars(); *last = Some((Instant::now(), count)); count }
    };
    leaves_room(count, patrol)
}

#[test]
fn street_cars_leave_places_for_players() {
    assert!(leaves_room(None, false) && leaves_room(Some(79), false));
    assert!(!leaves_room(Some(80), false) && !leaves_room(Some(100), false));
    assert!(leaves_room(Some(80), true) && leaves_room(Some(96), true));
    assert!(!leaves_room(Some(97), true) && !leaves_room(Some(100), true));
}

/// Entries in the ring: far more than requests in flight.
const RING: usize = 64;
/// An answer nobody claims within this is a car nobody wants.
const UNCLAIMED_FOR: Duration = Duration::from_secs(20);

/// `0xC0` bytes, 16-aligned: what the queue reads.
#[repr(C, align(16))]
struct Request([u8; 0xC0]);

impl Request {
    fn new(model: u64, at: [f32; 3], heading: f32) -> Self {
        let mut r = Request([0; 0xC0]);
        let mut put = |at: usize, b: &[u8]| r.0[at..at + b.len()].copy_from_slice(b);
        put(0x00, &model.to_le_bytes());
        put(0x1C, &u32::MAX.to_le_bytes());
        for (i, v) in [at[0], at[1], at[2].max(-99.0), 0.0].iter().enumerate() {
            put(0x20 + i * 4, &v.to_le_bytes());
        }
        put(0x30, &heading.to_le_bytes());
        put(0x38, &[1, 1, 0, 0]);
        put(0x3C, &(-1i32).to_le_bytes());
        put(0x48, &[1]);
        put(0x54, &3.0f32.to_le_bytes());
        put(0x60, &9u32.to_le_bytes());
        // +0x68: the pointer to the (empty) inline list at +0x70, set by the caller.
        put(0xA8, &heading.to_le_bytes());
        put(0xB4, &(-1i32).to_le_bytes());
        r
    }
}

/// The stubs and their ring, made once and never freed.
struct Stubs { success: usize, failure: usize, wanted: usize, ring: usize }

/// One ring entry: request id, a written flag, the car (0: failed).
const ENTRY: usize = 16;

fn stubs() -> Option<&'static Stubs> {
    static STUBS: OnceLock<Option<Stubs>> = OnceLock::new();
    STUBS.get_or_init(|| {
        // SAFETY: a fresh private allocation: one page of code, one of data.
        let mem = unsafe { VirtualAlloc(std::ptr::null(), 0x2000, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as usize;
        if mem == 0 { return None; }
        let (code, data) = (mem, mem + 0x1000);
        let counter = data;
        let ring = data + 16;
        let mut c: Vec<u8> = Vec::new();
        let rel = |c: &Vec<u8>, len_after: usize, target: usize| -> [u8; 4] {
            let next = code + c.len() + len_after;
            ((target as isize - next as isize) as i32).to_le_bytes()
        };
        // failure(ecx = id): the car is 0, then as success.
        c.extend([0x31, 0xD2]); // xor edx, edx
        let success = code + c.len();
        // success(ecx = id, rdx = car)
        c.extend([0xB8, 1, 0, 0, 0]); // mov eax, 1
        c.extend([0xF0, 0x0F, 0xC1, 0x05]); // lock xadd [rip+d], eax
        let d = rel(&c, 4, counter); c.extend(d);
        c.extend([0x83, 0xE0, (RING - 1) as u8]); // and eax, RING-1
        c.extend([0xC1, 0xE0, 0x04]); // shl eax, 4
        c.extend([0x4C, 0x8D, 0x05]); // lea r8, [rip+d]
        let d = rel(&c, 4, ring); c.extend(d);
        c.extend([0x49, 0x89, 0x54, 0x00, 0x08]); // mov [r8+rax+8], rdx
        c.extend([0x41, 0x89, 0x0C, 0x00]); // mov [r8+rax], ecx
        c.extend([0x41, 0xC7, 0x44, 0x00, 0x04, 1, 0, 0, 0]); // mov dword [r8+rax+4], 1
        c.extend([0xC3]); // ret
        while c.len() % 16 != 0 { c.push(0xCC); }
        let wanted = code + c.len();
        c.extend([0xB0, 0x01, 0xC3]); // mov al, 1; ret
        // SAFETY: `code` is this allocation's first page, writable now.
        unsafe { std::ptr::copy_nonoverlapping(c.as_ptr(), code as *mut u8, c.len()); }
        let mut old = 0u32;
        // SAFETY: the code page of our own allocation.
        if unsafe { VirtualProtect(code as *const _, 0x1000, PAGE_EXECUTE_READ, &mut old) } == 0 { return None; }
        let failure = code;
        Some(Stubs { success, failure, wanted, ring })
    }).as_ref()
}

/// Whether the title's code at the queue and its dispatches is the code this
/// was written against, and the stubs are there.
pub(crate) fn available() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        crate::pool::matches_code(SUBMIT, &SUBMIT_BYTES)
            && crate::pool::matches_code(SUCCESS_DISPATCH, &SUCCESS_DISPATCH_BYTES)
            && crate::pool::matches_code(OTHER_DISPATCH, &OTHER_DISPATCH_BYTES)
            && stubs().is_some()
    }) && !OFF.load(std::sync::atomic::Ordering::Relaxed)
}

/// Counts since load: asked, queued, cars handed back, no car, handed back
/// but not resolvable, unclaimed and retired.
static COUNTS: [std::sync::atomic::AtomicU32; 7] = [const { std::sync::atomic::AtomicU32::new(0) }; 7];
/// Answers other than queued, by status (0..=5, 6 for anything else).
static STATUS: [std::sync::atomic::AtomicU32; 7] = [const { std::sync::atomic::AtomicU32::new(0) }; 7];
fn count(i: usize) { COUNTS[i].fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
pub(crate) fn counts() -> String {
    let c: Vec<u32> = COUNTS.iter().map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).collect();
    let st: Vec<String> = STATUS.iter().enumerate().filter_map(|(i, n)| {
        let n = n.load(std::sync::atomic::Ordering::Relaxed);
        (n > 0).then(|| format!("{}x{n}", if i == 6 { "other".into() } else { i.to_string() }))
    }).collect();
    SHOW.store(true,std::sync::atomic::Ordering::Relaxed);
    let audit = answers(|a| format!("extra answers {}, unmatched {}, dropped before observed answer {}, evicted handles {}; unlisted cars in next tick log",
        a.book.extra,a.book.unknown,a.book.early,a.book.lost));
    format!("{audit}; asked {}, queued {}, cars back {} ({} given to our script), refused by the title {}, unresolved {}, unclaimed and retired {}; not queued by status: [{}]; the title counts {} cars of scripts, 100 at most", c[0], c[1], c[2], c[6], c[3], c[4], c[5], st.join(" "), script_cars().map_or("?".into(), |n| n.to_string()))
}

/// `mod sixm directcars off` turns it off (the search path again). Each car
/// is given to our script on arrival ([`register`]); without that (build 164)
/// it was a mission entity of no script that larp could not delete, and the
/// title's script cars filled up. 136 copies made and retired in a row with
/// the count of script cars flat (2026-12-12).
pub(crate) static OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// Separate observation only. Never changes queue ownership or stores callback pointers.
// Local recorder: stats::event coalesces same-kind events within a second.
fn trace(seq: u64, phase: &str) {
    crate::recorder::note(format!("E ev=car_receipt request={seq} phase={phase}"));
}
#[derive(Clone, Copy)]
struct Row { seq: u64, model: u64, since: Instant, seen: u64, dropped: bool }
#[derive(Default)]
struct Book {
    // Independent of the bounded diagnostics ring. Only a live claimant
    // can pin a sequence, and a repeated handle revokes it immediately.
    leases: HashMap<Guid,(u64,u64,crate::puppets::VehicleKey)>,
    rows: HashMap<u32, Row>,
    cars: std::collections::VecDeque<(Guid,u64,u64,Instant)>,
    extra: u64, unknown: u64, early: u64, lost: u64,
}
impl Book {
    fn proven(&self, g: Guid) -> Option<(u64,u64)> {
        self.cars.iter().find(|r| r.0 == g && r.1 != 0 && r.2 != 0).map(|r| (r.1,r.2))
    }
    fn ask(&mut self, id: u32, seq: u64, model: u64, pending: bool, now: Instant) {
        let ambiguous = pending || self.rows.contains_key(&id);
        if ambiguous { trace(seq,"unknown reason=id_reused"); }
        self.rows.insert(id, Row {seq:if ambiguous {0} else {seq}, model, since:now, seen:0, dropped:false});
    }
    fn answer(&mut self, id: u32, success: bool) -> (u64,u64) {
        let Some(row) = self.rows.get_mut(&id) else {
            self.unknown += 1;
            trace(0,"unmatched");
            return (0,0);
        };
        if row.seq == 0 { self.unknown += 1; trace(0,"unknown reason=id_reused"); return (0,0); }
        row.seen += 1;
        if row.seen > 1 { self.extra += 1; }
        trace(row.seq,&format!("answered ordinal={} success={} late={}",row.seen,success,row.dropped));
        (row.seq,row.model)
    }
    fn dropped(&mut self, id: u32, site: &str) {
        if let Some(row) = self.rows.get_mut(&id) && !row.dropped {
            if row.seq != 0 && row.seen == 0 { self.early += 1; }
            row.dropped = true;
            trace(row.seq,&format!("dropped site={site}"));
        }
    }
    fn expire(&mut self, now: Instant) {
        self.rows.retain(|_, row| {
            if now.saturating_duration_since(row.since) < Duration::from_secs(120) { return true; }
            if row.seq != 0 && row.seen == 0 { trace(row.seq,"timed_out"); }
            false
        });
    }
    fn delivered(&mut self, (mut seq,model): (u64,u64), g: Option<Guid>) {
        if let Some(g) = g {
            if self.leases.remove(&g).is_some() || self.cars.iter().any(|r|r.0==g) {
                self.cars.retain(|r|r.0!=g);
                trace(seq,"unknown reason=handle_repeated");
                seq=0;
            }
            if self.cars.len() == 700 {
                self.cars.pop_front();
                self.lost += 1;
            }
            self.cars.push_back((g,seq,model,Instant::now()));
            trace(seq,"resolved");
        } else { trace(seq,"refused reason=unresolved"); }
    }
}
pub(crate) fn forget_session() {
    answers(|a| a.book.leases.clear());
}

pub(crate) fn receipt(g: Guid) -> Option<(u64,u64)> {
    answers(|a| a.book.leases.get(&g).map(|&(seq,model,_)| (seq,model)))
}

pub(crate) fn for_slot(g: Guid, key: crate::puppets::VehicleKey) -> bool {
    answers(|a| a.book.leases.get(&g).is_some_and(|r| r.2 == key))
}

pub(crate) fn pin(g: Guid, key: crate::puppets::VehicleKey, id: u32, model: u64) -> bool {
    answers(|a| {
        let Some((seq,expected)) = a.book.proven(g) else { return false };
        if expected != model || !a.book.rows.get(&id).is_some_and(|r|
            r.seq == seq && r.seen == 1 && !r.dropped) { return false; }
        a.book.leases.insert(g,(seq,model,key));
        true
    })
}

#[test]
fn repeated_handle_and_unknown_request_are_not_car_proof() {
    let mut book = Book::default();
    let g = Guid { low: 3, high: 4 };
    let other = Guid { low: 3, high: 5 };
    book.delivered((1,77),Some(g));
    assert_eq!(book.proven(g),Some((1,77)));
    book.leases.insert(g,(1,77,crate::puppets::VehicleKey::Player(1)));
    for n in 1..=701 { book.delivered((n,88),Some(Guid { low: 8, high: n })); }
    assert_eq!(book.proven(g),None);
    assert_eq!(book.leases[&g].0,1);
    assert_eq!(book.proven(other),None);
    book.delivered((2,77),Some(g));
    assert!(!book.leases.contains_key(&g));
    assert_eq!(book.proven(g),None);
    book.delivered((0,77),Some(other));
    assert_eq!(book.proven(other),None);
}

pub(crate) fn dropped(id: u32, site: &str) {
    answers(|a| a.book.dropped(id,site));
}
pub(crate) fn disposition(g: Guid, phase: &str, gone: bool) {
    if gone { answers(|a| { a.book.leases.remove(&g); }); }
    answers(|a| a.book.cars.retain(|&(car,seq,_,_)| {
        if car != g { return true; }
        if seq!=0 { trace(seq, phase); }
        !gone
    }));
}
static SHOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn show(m: &larp_mod_api::Mod) {
    use crate::{game,world};
    let cars = answers(|a| a.book.cars.clone());
    let here = game::player_ped(m).and_then(|p| game::coords(m,p));
    let view = crate::net::view().unwrap_or_default();
    let testing = TEST.lock().unwrap_or_else(|e|e.into_inner()).as_ref().and_then(|t|t.2);
    let mut missing = 0;
    let mut unreadable = 0;
    for (g,seq,expected,when) in cars.into_iter().rev() {
        if seq==0 { unreadable += 1; continue; }
        if Some(g)==testing || crate::puppets::is_puppet(g) || crate::puppets::verifying_car(g)
            || !crate::objects::private_car(&view,g) || crate::is_ours(g) { continue; }
        match world::existence(m,g) {
            Some(false) => { disposition(g,"gone",true); continue; }
            None => { unreadable += 1; continue; }
            Some(true) => {}
        }
        let Some(model) = world::model_of(m,g) else { unreadable += 1; continue; };
        if model!=expected {
            disposition(g,"unknown reason=model_changed",true);
            unreadable+=1;
            continue;
        }
        let distance = here.zip(game::coords(m,g)).map_or("?".into(),|(a,b)|format!("{:.1}",a.distance(b)));
        let seats = m.call(larp_mod_api::natives::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS,
            &larp_mod_api::Args::new().guid(g)).map(|v|v.int()).filter(|n|(0..=world::MAX_PASSENGERS).contains(n));
        let empty = seats.and_then(|n| {
            for i in -1..n { if world::seat_occupant(m,g,i)?.is_some() { return Some(false); } }
            Some(true)
        });
        missing += 1;
        m.log(&format!("unlisted_candidate request={seq} age_s={} model={model:016x} distance_m={distance} empty={empty:?}",when.elapsed().as_secs()));
    }
    m.log(&format!("directcars: {missing} candidates, {unreadable} unknown; observations only"));
}

#[test]
fn receipts_follow_answers_and_drops() {
    let mut b = Book::default();
    let t = Instant::now();
    b.ask(1,11,77,false,t);
    b.answer(1,true); b.answer(1,true);
    assert_eq!((b.extra,b.rows[&1].seen),(1,2));
    b.ask(2,12,77,false,t);
    b.dropped(2,"timeout"); b.dropped(2,"again");
    b.answer(2,true);
    assert_eq!((b.rows[&2].seq,b.rows[&2].seen,b.early),(12,1,1));
    b.ask(3,13,77,false,t); b.dropped(3,"lost");
    b.expire(t+Duration::from_secs(119));
    assert!(b.rows.contains_key(&3));
    b.expire(t+Duration::from_secs(120));
    assert!(b.rows.is_empty());
    b.answer(3,true);
    assert_eq!((b.early,b.unknown),(2,1));
}

/// What came back for each request, and when, on the game thread.
#[derive(Default)]
struct Answers { book: Book, got: HashMap<u32, (usize, Instant, (u64,u64))>, asked: HashMap<u32, Instant> }
static ANSWERS: Mutex<Option<Answers>> = Mutex::new(None);
fn answers<T>(f: impl FnOnce(&mut Answers) -> T) -> T {
    f(ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Answers::default))
}

/// Asks the title's queue for a car. `Some(id)` when it queued it.
pub(crate) fn submit(key: Option<crate::puppets::VehicleKey>, model: u64, at: [f32; 3], heading_degrees: f32) -> Option<u32> {
    if !available() || model == 0 || !at.iter().all(|v| v.is_finite())
        || at[0].abs() >= 32_000.0 || at[1].abs() >= 32_000.0 || at[2].abs() >= 2_600.0 { return None; }
    let s = stubs()?;
    let base = crate::pool::title()?;
    use crate::puppets::VehicleKey::*;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = SEQ.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
    let (kind,object) = match key {
        Some(Npc(n)) => ("npc",n), Some(Shared(n)) => ("shared",n), Some(Manual(n)) => ("manual",n),
        Some(Player(_)) => ("private",0), None => ("test",0),
    };
    trace(seq,&format!("asked kind={kind} object={object} model={model:016x} generation={seq}"));
    let mut r = Request::new(model, at, heading_degrees.to_radians());
    let list = r.0.as_ptr() as usize + 0x70;
    r.0[0x68..0x70].copy_from_slice(&(list as u64).to_le_bytes());
    let callbacks: [u64; 12] = [0, s.success as u64, 0, 0, 0, s.failure as u64, 0, 0, 0, s.wanted as u64, 0, 0];
    let mut status = 0u32;
    // SAFETY: the entry's code was checked (available); the request and
    // descriptors are read during the call and copied into the queue.
    let id = unsafe {
        let f: extern "system" fn(*mut Request, *const u64, *mut u32) -> u32 = std::mem::transmute(base + SUBMIT);
        f(&mut r, callbacks.as_ptr(), &mut status)
    };
    let queued = status == QUEUED && id != u32::MAX;
    count(0); if queued { count(1); } else { STATUS[(status as usize).min(6)].fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    let full = if status == REFUSED { script_cars().map_or(String::new(), |n| format!(" script_cars={n}")) } else { String::new() };
    crate::stats::event(format!("ev=direct_car phase=submit model={model:016x} status={status} queued={}{full}", u8::from(queued)));
    if !queued { trace(seq,&format!("refused status={status}")); }
    queued.then(|| { answers(|a| {
        let now = Instant::now();
        a.book.ask(id,seq,model,a.got.contains_key(&id),now);
        a.asked.insert(id,now);
    }); id })
}

/// Moves the ring's answers into [`ANSWERS`]. Game thread, every tick.
fn drain() {
    let Some(s) = stubs() else { return };
    for i in 0..RING {
        let e = s.ring + i * ENTRY;
        // SAFETY: our own ring; the flag is written last by the stub (x86
        // stores are not reordered with other stores).
        unsafe {
            let flag = &*((e + 4) as *const std::sync::atomic::AtomicU32);
            if flag.load(std::sync::atomic::Ordering::Acquire) != 1 { continue; }
            let id = (e as *const u32).read_volatile();
            let car = ((e + 8) as *const usize).read_volatile();
            flag.store(0, std::sync::atomic::Ordering::Release);
            answers(|a| {
                let stamp=a.book.answer(id,car != 0);
                if let Some((_,_,old))=a.got.insert(id,(car,Instant::now(),stamp)) {
                    trace(old.0,"previous_answer_overwritten");
                }
            });
        }
    }
}

/// What request `id` got: `None` still on its way, `Some(None)` no car,
/// `Some(Some(guid))` the car, live in the pool. Taken once.
pub(crate) fn take(id: u32, story: bool, accept: impl FnOnce(Guid) -> bool) -> Option<Option<Guid>> {
    drain();
    let (car, _, stamp) = answers(|a| { let got = a.got.remove(&id); if got.is_some() { a.asked.remove(&id); } got })?;
    if story && !answers(|a| a.book.rows.get(&id).is_some_and(|row|
        row.seq != 0 && row.seq == stamp.0 && row.seen == 1 && !row.dropped)) {
        return Some(None);
    }
    if car == 0 {
        trace(stamp.0,"refused reason=no_car");
        count(3);
        crate::stats::event("ev=direct_car phase=failed".to_string());
        return Some(None);
    }
    // SAFETY: the game thread, outside the native lock; the car was just
    // made for us (a mission car of owner 6) and nothing else removes it.
    let guid = unsafe { crate::pool::guid_for_created(crate::pool::CreatedKind::Vehicle, car) };
    // Resolve duplicates before accepting ownership. No book lock is held
    // across the caller's claim check. Never defer or retain the raw answer.
    answers(|a| a.book.delivered(stamp,guid));
    if let Some(g) = guid {
        count(2);
        if story && !accept(g) { return Some(None); }
        if register(car) { count(6); }
    } else { count(4); crate::stats::event("ev=direct_car phase=unresolved".to_string()); }
    Some(guid)
}

/// Request `id` is no longer wanted (its copy went or gave up waiting).
pub(crate) fn abandon(id: u32) {
    dropped(id,"bind_timeout");
    answers(|a| { a.asked.remove(&id); });
}

fn stale_answers(a:&mut Answers, now:Instant) -> Vec<(u32,usize,(u64,u64))> {
        let gone: Vec<u32> = a.got.iter()
            .filter(|(id, (_, at, _))| !a.asked.contains_key(id) || now.saturating_duration_since(*at) > UNCLAIMED_FOR)
            .map(|(id, _)| *id).collect();
        a.asked.retain(|_, at| now.saturating_duration_since(*at) < Duration::from_secs(120));
        gone.into_iter().filter_map(|id| a.got.remove(&id).map(|(car, _, stamp)| (id, car, stamp))).collect()
}

#[test]
fn pending_generation_outlives_request() {
    let mut a=Answers::default();
    let t=Instant::now();
    a.asked.insert(1,t);
    a.book.ask(1,21,77,false,t);
    a.book.dropped(1,"left_view");
    let stamp=a.book.answer(1,true);
    a.got.insert(1,(0,t+Duration::from_secs(119),stamp));
    let end=t+Duration::from_secs(120);
    assert!(stale_answers(&mut a,end).is_empty());
    a.book.expire(end);
    assert!(a.book.rows.is_empty());
    assert_eq!(stale_answers(&mut a,end+Duration::from_secs(1)),vec![(1,0,(21,77))]);
    a.book.ask(1,22,77,false,end);
    a.book.ask(1,23,88,false,end);
    assert_eq!(a.book.answer(1,true),(0,0));
}

/// Every tick: cars that came for requests nobody wants any more are retired.
pub(crate) fn tick(m: &larp_mod_api::Mod) {
    if stubs().is_none() { return; }
    test_tick(m);
    if OWNER_THREAD.load(std::sync::atomic::Ordering::Relaxed) == 0
        && let Some(r) = m.call(larp_mod_api::natives::GET_ID_OF_THIS_THREAD, &larp_mod_api::Args::new()) {
        OWNER_THREAD.store(r.int() as u32, std::sync::atomic::Ordering::Relaxed);
    }
    drain();
    let stale = answers(|a| stale_answers(a,Instant::now()));
    for (id, car, stamp) in stale {
        dropped(id,"stale_tick");
        // No live claimant: do not register or retire a delayed raw answer in story.
        if !crate::story::free(m) { continue; }
        if car == 0 { trace(stamp.0,"refused reason=no_car"); continue; }
        register(car);
        // SAFETY: as in [`take`].
        if let Some(g) = unsafe { crate::pool::guid_for_created(crate::pool::CreatedKind::Vehicle, car) } {
            answers(|a| a.book.delivered(stamp,Some(g)));
            count(5);
            crate::stats::event("ev=direct_car phase=unclaimed_retired".to_string());
            crate::puppets::retire_car(m, g);
        } else { trace(stamp.0,"refused reason=unresolved"); }
    }
    answers(|a| a.book.expire(Instant::now()));
    if SHOW.swap(false,std::sync::atomic::Ordering::Relaxed) { show(m); }
}

/// `mod sixm directcars test`: one car from the queue beside the player,
/// checked to be ours and deleted again.
static TEST: Mutex<Option<(u32, Instant, Option<Guid>)>> = Mutex::new(None);

pub(crate) fn test(m: &larp_mod_api::Mod) -> String {
    if !crate::story::free(m) { return "direct test disabled in story".into(); }
    let Some(player) = crate::game::player_ped(m) else { return "no player".into() };
    let Some((at, _)) = crate::world::ahead_of(m, player, 6.0) else { return "no position".into() };
    let model = crate::world::DEFAULT_CAR;
    if !crate::world::load_model(m, model) { return "the model is loading; ask again".into() }
    let was = OFF.swap(false, std::sync::atomic::Ordering::Relaxed);
    let id = submit(None, model, [at.x, at.y, at.z], 0.0);
    OFF.store(was, std::sync::atomic::Ordering::Relaxed);
    match id {
        Some(id) => { if let Some((prev,_,_)) = TEST.lock().unwrap_or_else(|e| e.into_inner()).replace((id, Instant::now(), None)) { dropped(prev,"test_replaced"); } format!("asked: request {id}") }
        None => format!("not queued; {}", counts()),
    }
}

fn test_tick(m: &larp_mod_api::Mod) {
    let mut t = TEST.lock().unwrap_or_else(|e| e.into_inner());
    let Some((id, since, car)) = t.as_mut() else { return };
    if !crate::story::free(m) { *t = None; return; }
    match car {
        None => match take(*id, !crate::story::free(m), |_| false) {
            Some(Some(g)) => {
                let ours = m.call(larp_mod_api::natives::DOES_ENTITY_BELONG_TO_THIS_SCRIPT, &larp_mod_api::Args::new().guid(g).bool(false)).is_some_and(|r| r.bool());
                m.log(&format!("direct car test: request {id} made {g}; belongs to our script: {ours}"));
                *car = Some(g); *since = Instant::now();
            }
            Some(None) => { m.log(&format!("direct car test: request {id} failed")); *t = None; }
            None if since.elapsed() > Duration::from_secs(10) => { dropped(*id,"test_timeout"); m.log(&format!("direct car test: request {id} no answer in 10 s")); *t = None; }
            None => {}
        },
        Some(g) if since.elapsed() > Duration::from_secs(4) => {
            let g = *g;
            let asked = crate::world::delete(m, g, true);
            disposition(g,"test_delete_requested",asked);
            m.log(&format!("direct car test: delete asked {asked}"));
            *t = None;
        }
        Some(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_request_has_the_queues_layout() {
        let r = Request::new(0x1122334455667788, [1.0, 2.0, -500.0], 0.5);
        assert_eq!(u64::from_le_bytes(r.0[0..8].try_into().unwrap()), 0x1122334455667788);
        assert_eq!(f32::from_le_bytes(r.0[0x28..0x2C].try_into().unwrap()), -99.0);
        assert_eq!(f32::from_le_bytes(r.0[0x30..0x34].try_into().unwrap()), 0.5);
        assert_eq!(&r.0[0x38..0x3C], &[1, 1, 0, 0]);
        assert_eq!(i32::from_le_bytes(r.0[0x3C..0x40].try_into().unwrap()), -1);
        assert_eq!(r.0[0x48], 1);
        assert_eq!(u32::from_le_bytes(r.0[0x60..0x64].try_into().unwrap()), 9);
        assert_eq!(f32::from_le_bytes(r.0[0xA8..0xAC].try_into().unwrap()), 0.5);
        assert_eq!(std::mem::align_of::<Request>(), 16);
    }
    #[test]
    fn the_stubs_record_answers_in_their_ring() {
        let s = stubs().expect("stubs");
        // SAFETY: calling our own stubs as the title would.
        unsafe {
            let ok: extern "system" fn(u32, usize) = std::mem::transmute(s.success);
            let no: extern "system" fn(u32) = std::mem::transmute(s.failure);
            let wanted: extern "system" fn(u32) -> u8 = std::mem::transmute(s.wanted);
            ok(41, 0xABCD_0000);
            no(42);
            assert_eq!(wanted(43), 1);
        }
        drain();
        answers(|a| {
            assert_eq!(a.got.get(&41).map(|g| g.0), Some(0xABCD_0000));
            assert_eq!(a.got.get(&42).map(|g| g.0), Some(0));
            a.got.clear();
        });
    }
}
