//! The switch on a host that loads `sixm.dll` alone, as `sixm_host.dll` does:
//! a title made up here starts the story's scripts, shows its loading screen
//! and runs what it was let start.

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_void};
use std::time::{Duration, Instant};

use larp_mod_api::{Api, CommandFn, Mod, RawPad, RawRow, ScriptStartFn, TickFn, VERSION, natives as n};

use super::*;
use crate::modeswitch;

const STORY000: u32 = 0x5B5E_EFFE;
const LOADERS: [u32; 3] = [0x8A6A_62BF, 0x074C_5C69, 0x77ED_AB43];
const MISSION: u32 = 0x71BD_9CF7;

#[derive(Default)]
struct Title {
    /// Running scripts: thread id and name hash.
    threads: Vec<(u32, u32)>,
    /// Asked to exit: gone at their next run, as the title's are.
    leaving: Vec<u32>,
    next: u32,
    at: usize,
    loading: bool,
    resumes: u32,
    max_wanted: i32,
    stars: i32,
    police_ignore: bool,
    wanted_disabled: bool,
    cleared_wanted: Vec<Vec<u64>>,
    world_applied: bool,
    bare: bool,
    filter: Option<(ScriptStartFn, usize)>,
    said: Vec<String>,
}
thread_local! {
    static TITLE: RefCell<Title> = RefCell::new(Title::default());
    static DATA: RefCell<CString> = RefCell::new(CString::default());
}

extern "C" fn invoke(hash: u64, args: *const u64, count: u32, out: *mut u64) -> bool {
    // SAFETY: by the ABI, `count` slots and room for four results.
    let (args, out) = unsafe { (std::slice::from_raw_parts(args, count as usize), std::slice::from_raw_parts_mut(out, 4)) };
    out.fill(0);
    TITLE.with_borrow_mut(|t| {
        match hash {
            n::GET_IS_LOADING_SCREEN_ACTIVE => out[0] = t.loading.into(),
            n::IS_SCREEN_FADED_IN => out[0] = (!t.loading).into(),
            n::PLAYER_PED_ID if !t.loading => out[..2].copy_from_slice(&[100, 200]),
            n::_REQUEST_STORY_RESUME => t.resumes += 1,
            n::GET_PLAYER_WANTED_LEVEL => out[0] = t.stars as u64,
            n::SET_POLICE_IGNORE_PLAYER => t.police_ignore = args[2] != 0,
            n::_SET_DISABLE_PLAYER_WANTED_LEVEL => t.wanted_disabled = args[2] != 0,
            n::CLEAR_PLAYER_WANTED_LEVEL => {
                t.cleared_wanted.push(args.to_vec());
                t.stars = 0;
            }
            n::GET_MAX_WANTED_LEVEL => out[0] = t.max_wanted as u64,
            n::SET_MAX_WANTED_LEVEL => t.max_wanted = args[0] as i32,
            n::SET_AI_MELEE_WEAPON_DAMAGE_MODIFIER => t.world_applied = true,
            0x2327_97B2_C6C7_D147 => t.at = 0,
            0x817C_8283_C31C_04E9 => {
                out[0] = t.threads.get(t.at).map_or(0, |x| x.0).into();
                t.at += 1;
            }
            0xCA4D_7C2F_8DB3_4762 => out[0] = t.threads.iter().find(|x| u64::from(x.0) == args[0]).map_or(0, |x| x.1).into(),
            0xA852_9B93_821B_9BCE => t.leaving.push(args[0] as u32),
            _ => return false,
        }
        true
    })
}

extern "C" fn on_script_start(filter: ScriptStartFn, user: *mut c_void) {
    TITLE.with_borrow_mut(|t| t.filter = Some((filter, user as usize)));
}
extern "C" fn bare_content(on: bool) {
    TITLE.with_borrow_mut(|t| t.bare = on);
}
extern "C" fn log(_: *const c_char, text: *const c_char) {
    // SAFETY: by the ABI, NUL-ended.
    let text = unsafe { std::ffi::CStr::from_ptr(text) }.to_string_lossy().into_owned();
    TITLE.with_borrow_mut(|t| t.said.push(text));
}
extern "C" fn data_dir() -> *const c_char {
    DATA.with_borrow(|d| d.as_ptr())
}
extern "C" fn register(_: TickFn, _: *mut c_void) {}
extern "C" fn key(_: u32) -> bool { false }
extern "C" fn exists(_: u64) -> bool { true }
extern "C" fn ticks() -> u64 { 0 }
extern "C" fn command(_: *const c_char, _: CommandFn, _: *mut c_void) {}
extern "C" fn reply(_: *const c_char) {}
extern "C" fn panel(_: u32, _: u16, _: *const RawRow, _: u32) -> bool { true }
extern "C" fn hide(_: u32) {}
extern "C" fn notify(_: *const c_char, _: u32) {}
extern "C" fn toggle(_: bool) {}
extern "C" fn pad(_: *mut RawPad) -> bool { false }
extern "C" fn seconds() -> f64 { 0.0 }
extern "C" fn typed(_: *mut u32, _: u32) -> u32 { 0 }
static API: Api = Api {
    size: std::mem::size_of::<Api>() as u32, version: VERSION, log, on_tick: register,
    invoke, key_pressed: key, key_down: key, native_exists: exists, tick_count: ticks,
    on_command: command, reply, show_panel: panel, hide_panel: hide, notify,
    capture_input: toggle, pad, pad_pressed: key, data_dir, on_unload: register,
    seconds, on_script_start, bare_content, want_text: toggle, typed,
};

/// The title starts a script, if the mod lets it.
fn script(hash: u32) -> bool {
    let filter = TITLE.with_borrow(|t| t.filter);
    if let Some((f, user)) = filter
        && !f(hash, user as *mut c_void)
    {
        return false;
    }
    TITLE.with_borrow_mut(|t| {
        t.next += 1;
        t.threads.push((t.next, hash));
    });
    true
}

fn hashes() -> Vec<u32> {
    TITLE.with_borrow(|t| t.threads.iter().map(|x| x.1).collect())
}

/// Ticks as `lib.rs` does until `done`, or fails.
fn run(m: &Mod, what: &str, done: impl Fn() -> bool) {
    let began = Instant::now();
    while !done() {
        assert!(began.elapsed() < Duration::from_secs(12), "{what}: {:?}", TITLE.with_borrow(|t| t.said.clone()));
        tick(m);
        modeswitch::tick(m);
        TITLE.with_borrow_mut(|t| {
            let leaving = std::mem::take(&mut t.leaving);
            t.threads.retain(|x| !leaving.contains(&x.0));
        });
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The title loads a save: the loading screen, the story and its loaders.
fn load_a_save(m: &Mod) {
    TITLE.with_borrow_mut(|t| {
        t.threads.clear();
        t.loading = true;
    });
    for s in std::iter::once(STORY000).chain(LOADERS) {
        assert!(script(s), "{s:08x} refused while the world comes up");
    }
    for _ in 0..5 {
        tick(m);
        modeswitch::tick(m);
    }
    TITLE.with_borrow_mut(|t| t.loading = false);
}

fn switch(m: &Mod, story: bool) {
    let before = TITLE.with_borrow(|t| t.resumes);
    modeswitch::begin(m, story, None).unwrap();
    run(m, "the save asked for", || TITLE.with_borrow(|t| t.resumes) > before);
    assert_eq!(TITLE.with_borrow(|t| t.bare), !story, "the content of the mode chosen");
    load_a_save(m);
    run(m, "the switch done", || !modeswitch::busy());
    assert_eq!(active(m), story);
    assert!(!must_switch(m, story) && must_switch(m, !story));
}

/// As if this were another copy of the mod, or another game.
fn loaded_again(m: &Mod) {
    OWN.store(0, Ordering::Relaxed);
    read_again();
    TITLE.with_borrow_mut(|t| (t.filter, t.bare) = (None, false));
    start(m);
}

#[test]
fn both_ways_restart_and_reload_where_only_sixm_is_loaded() {
    let _mode = MODE_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("sixm-switch-test-{}", std::process::id()));
    let data = dir.join("mods-data/sixm");
    std::fs::create_dir_all(&data).unwrap();
    DATA.with_borrow_mut(|d| *d = CString::new(data.to_str().unwrap()).unwrap());
    let m = Mod::new(&API, "sixm").unwrap();
    // What build 178 left behind on such a host.
    std::fs::create_dir_all(dir.join("mods-data/larp_freemode")).unwrap();
    std::fs::write(dir.join("mods-data/larp_freemode/active.txt"), "1 story").unwrap();
    ALONE.store(true, Ordering::Relaxed);

    // A first game: online at once, with nobody switching.
    start(&m);
    assert!(TITLE.with_borrow(|t| t.bare) && !active(&m) && !must_switch(&m, false));

    // Story mode chosen to start in: the story runs, whatever it starts.
    prefer(&m, true).unwrap();
    loaded_again(&m);
    load_a_save(&m);
    assert!(script(MISSION) && active(&m) && must_switch(&m, false));
    let mut sharing = crate::wanted::Sharing::new();
    let player = larp_mod_api::game::player_ped(&m).unwrap();
    let view = larp_net::View::default();
    sharing.respawned(&m, player, &view);
    TITLE.with_borrow(|t| assert!(t.cleared_wanted.is_empty(), "story owns its respawn"));
    // And online chosen again.
    prefer(&m, false).unwrap();

    switch(&m, false);
    run(&m, "the story's scripts ended", || hashes() == [STORY000]);
    assert!(!script(MISSION), "a mission started in free roam");
    // On a server without SHARED_WANTED (an old one, or `wanted = false`)
    // the police stay away: the cap is 0 while connected.
    TITLE.with_borrow_mut(|t| t.max_wanted = 3);
    crate::combat::apply_world(&m, &larp_net::View::default());
    TITLE.with_borrow(|t| {
        assert!(t.world_applied, "the connected world update was skipped");
        assert_eq!(t.max_wanted, 0, "police on a server without wanted levels");
    });
    // A connected Free Roam tick on a server with wanted levels gives the
    // title's own cap back at once, and then leaves it alone.
    let mut wanted_server = larp_net::View::default();
    wanted_server.mod_bits = larp_net::world::SHARED_WANTED;
    crate::combat::apply_world(&m, &wanted_server);
    TITLE.with_borrow(|t| assert_eq!(t.max_wanted, 3, "the title's wanted cap was not put back"));
    crate::combat::apply_world(&m, &wanted_server);
    TITLE.with_borrow(|t| assert_eq!(t.max_wanted, 3, "Free Roam changed the title's wanted cap"));

    // A Free Roam respawn clears only our stars, even on an older server.
    sharing.respawned(&m, player, &view);
    TITLE.with_borrow(|t| {
        assert_eq!(t.cleared_wanted, [vec![100, 200]]);
        assert_eq!(t.max_wanted, 3);
    });

    // The title can reassert the previous pursuit after a single clear.
    TITLE.with_borrow_mut(|t| t.stars = 3);
    sharing.respawned(&m, player, &view);
    TITLE.with_borrow(|t| {
        assert!(t.police_ignore && t.wanted_disabled, "police can reacquire the revived player");
        assert_eq!((t.stars, t.max_wanted), (0, 0));
    });

    TITLE.with_borrow_mut(|t| t.stars = 3);
    sharing.maintain(&m, Instant::now());
    TITLE.with_borrow(|t| assert_eq!(t.stars, 0, "the previous pursuit came back"));
    let later = Instant::now() + Duration::from_secs(2);
    sharing.maintain(&m, later);
    TITLE.with_borrow_mut(|t| {
        assert!(!t.police_ignore && !t.wanted_disabled);
        assert_eq!(t.max_wanted, 3);
        t.stars = 2;
    });
    sharing.maintain(&m, later);
    TITLE.with_borrow(|t| assert_eq!(t.stars, 2, "a new pursuit must be possible"));

    // Even when death already brought the stars to zero the police may
    // still be targeting us. Disconnecting must undo both overrides.
    sharing.died(&m, player);
    TITLE.with_borrow(|t| assert_eq!(t.stars, 0));
    sharing.respawned(&m, player, &view);
    TITLE.with_borrow(|t| assert!(t.police_ignore && t.wanted_disabled));
    sharing.stop(&m);
    TITLE.with_borrow(|t| {
        assert!(!t.police_ignore && !t.wanted_disabled);
        assert_eq!(t.max_wanted, 3);
    });

    let shops = crate::script_markers::joaat("worldshops");
    assert!(script(shops), "the game's own shop event was refused");
    assert!(!script(MISSION), "shop activity must not admit a mission");

    // An update of sixm in that world: still free roam, and what slipped in is ended.
    loaded_again(&m);
    TITLE.with_borrow_mut(|t| t.threads.push((900, MISSION)));
    run(&m, "what slipped in ended", || hashes() == [STORY000, shops]);
    assert!(!script(MISSION) && TITLE.with_borrow(|t| t.bare) && !must_switch(&m, false));

    // The game started again: free roam at once, with nobody switching.
    std::fs::write(own_file(&m), "free 1 up").unwrap();
    loaded_again(&m);
    assert!(TITLE.with_borrow(|t| t.bare) && !active(&m) && !must_switch(&m, false));
    load_a_save(&m);
    assert!(script(shops));
    run(&m, "free roam after a restart", || hashes() == [STORY000, shops]);

    // And the story again, for good.
    switch(&m, true);
    assert!(script(MISSION));
    run(&m, "a while of story", {
        let began = Instant::now();
        move || began.elapsed() > Duration::from_secs(1)
    });
    assert_eq!(hashes().len(), 2 + LOADERS.len());
    loaded_again(&m);
    assert!(active(&m) && script(MISSION) && !TITLE.with_borrow(|t| t.bare));

    // With the free-roam mod there after all, the mode is its own.
    std::fs::write(own_file(&m), "free 1").unwrap();
    std::fs::write(dir.join("mods-data/larp_freemode/active.txt"), format!("{} story", std::process::id())).unwrap();
    loaded_again(&m);
    assert!(active(&m) && OWN.load(Ordering::Relaxed) == 0);

    // Cold starts, in another game than the one noted (process 1).
    std::fs::remove_file(dir.join("mods-data/larp_freemode/active.txt")).unwrap();
    let chosen = || std::fs::read_to_string(chosen_file(&m)).ok();

    // Story mode saved by build 187, nothing chosen yet: story, once taken
    // over as the choice, and without the last world being up.
    let _ = std::fs::remove_file(chosen_file(&m));
    std::fs::write(own_file(&m), "story 1 up").unwrap();
    loaded_again(&m);
    assert!(active(&m) && !TITLE.with_borrow(|t| t.bare));
    assert_eq!(chosen().as_deref(), Some("story"));
    // Online saved so: online, its world not taken for up.
    let _ = std::fs::remove_file(chosen_file(&m));
    std::fs::write(own_file(&m), "free 1 up").unwrap();
    loaded_again(&m);
    assert!(!active(&m) && TITLE.with_borrow(|t| t.bare) && !roam::up());
    assert_eq!(chosen().as_deref(), Some("free"));

    // Online chosen, a story server joined through the browser (the switch
    // noted story mode), then the game started again: online, and that
    // story server is not joined.
    std::fs::write(own_file(&m), "story 1").unwrap();
    std::fs::write(data.join("last-server.txt"), "127.0.0.1:30120").unwrap();
    std::fs::write(data.join("last-server-mode.txt"), "story").unwrap();
    loaded_again(&m);
    assert!(!active(&m) && TITLE.with_borrow(|t| t.bare));
    crate::net::rejoin(&m);
    assert_eq!(crate::net::take_autojoin(), None);
    // A server joined online is joined again by an online game, and one
    // noted by an older build, without its mode, too.
    std::fs::write(data.join("last-server-mode.txt"), "free").unwrap();
    crate::net::rejoin(&m);
    assert_eq!(
        crate::net::take_autojoin().as_deref(),
        Some("127.0.0.1:30120")
    );
    std::fs::remove_file(data.join("last-server-mode.txt")).unwrap();
    crate::net::rejoin(&m);
    assert_eq!(
        crate::net::take_autojoin().as_deref(),
        Some("127.0.0.1:30120")
    );
    // Story mode chosen: it starts on your own, whatever was joined.
    prefer(&m, true).unwrap();
    loaded_again(&m);
    assert!(active(&m));
    crate::net::rejoin(&m);
    assert_eq!(crate::net::take_autojoin(), None);

    OWN.store(0, Ordering::Relaxed);
    ALONE.store(false, Ordering::Relaxed);
    read_again();
    let _ = std::fs::remove_dir_all(dir);
}
