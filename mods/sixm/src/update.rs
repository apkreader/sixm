//! Updates itself: at load and roughly every minute, a thread asks the latest
//! release for a newer `sixm.dll` signed with the release key. It is put over
//! the one in the mods' folder (which is loaded from a copy), and larp loads
//! it as it does any changed mod. Every automatic install waits while connected.
//! F9: `update check` checks without applying during play; `update now` explicitly
//! requests a check and applies the verified result. `LARP_SIXM_UPDATE_EVERY` overrides
//! the normal 45?75 second interval; errors and rate limits lengthen it.
//! `no-update.txt` in the mod's data folder turns it off.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use larp_mod_api::Mod;
use larp_net::update::{Checked, FROM, Failure, Validator, check};
#[path = "update_policy.rs"]
mod policy;

/// This build. Raised for every release: only a higher one replaces it.
pub const BUILD: u32 = 192;
/// The release key's public half.
const KEY: &str = larp_net::update::RELEASE_KEY;

type Found = Result<Checked, Failure>;
struct State {
    check: Option<JoinHandle<Found>>,
    finished: Option<Instant>,
    interval: Duration,
    failures: u32,
    manual: bool,
    apply_requested: bool,
    server_wait: Duration,
    install_failed: Option<InstallError>,
    validator: Option<Validator>,
    waiting: Option<(u32, Vec<u8>)>,
    written: bool,
    join_wait: Option<(Stage, Instant)>,
    said: String,
}
static STATE: Mutex<State> = Mutex::new(State {
    check: None,
    finished: None,
    interval: Duration::ZERO,
    failures: 0,
    manual: false,
    apply_requested: false,
    server_wait: Duration::ZERO,
    install_failed: None,
    validator: None,
    waiting: None,
    written: false,
    join_wait: None,
    said: String::new(),
});
fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}
fn say(m: &Mod, text: String) {
    m.log(&format!("update: {text}"));
    state().said = text;
}
fn from() -> String {
    std::env::var("LARP_SIXM_UPDATE").unwrap_or_else(|_| FROM.to_owned())
}
fn file() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("LARP_MODS")?).join("sixm.dll");
    p.is_file().then_some(p)
}
const OFF_FILE: &str = "no-update.txt";

fn off(m: &Mod) -> bool {
    m.data_dir().join(OFF_FILE).exists()
}

/// Whether SixM updates itself.
pub fn enabled(m: &Mod) -> bool {
    !off(m)
}

/// Turns updating itself on or off (the settings).
pub fn set_enabled(m: &Mod, on: bool) -> Result<String, String> {
    keep_off(&m.data_dir(), !on).map_err(|e| format!("couldn't save that: {e}"))?;
    // Started with updates off, the checker never ran, so nothing is due:
    // it starts now, as at load, and goes on by the usual policy after.
    if on {
        let mut s = state();
        if s.check.is_none() && s.finished.is_none() {
            ask(&mut s, false);
        }
    }
    Ok(if on {
        "SixM updates itself again.".into()
    } else {
        "SixM won't update itself until this is turned back on.".into()
    })
}

/// Writes or removes `no-update.txt` in `dir`.
fn keep_off(dir: &std::path::Path, off: bool) -> std::io::Result<()> {
    let file = dir.join(OFF_FILE);
    if off {
        std::fs::create_dir_all(dir)?;
        std::fs::write(
            file,
            "Updates turned off in SixM's settings. Delete this file, or turn them on there, to update again.\n",
        )
    } else {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// A check for an update, asked for now (the settings' button).
pub fn check_now(m: &Mod) -> String {
    manual(m, false)
}

/// What the updater said last.
pub fn said() -> String {
    state().said.clone()
}
fn interval() -> Option<u64> {
    std::env::var("LARP_SIXM_UPDATE_EVERY").ok()?.parse().ok()
}
fn roll() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}
fn ask(s: &mut State, manual: bool) -> String {
    if s.check.is_some() {
        s.manual |= manual;
        return "a check is already running".into();
    }
    let from = from();
    let have = s.waiting.as_ref().map_or(BUILD, |(b, _)| BUILD.max(*b));
    let prior = s.validator.clone();
    match std::thread::Builder::new()
        .name("sixm-update".into())
        .spawn(move || check(&from, KEY, have, prior.as_ref()))
    {
        Ok(t) => {
            s.check = Some(t);
            s.manual = manual;
            s.said = "checking the release manifest".into();
            s.said.clone()
        }
        Err(_) => {
            s.finished = Some(Instant::now());
            s.failures = s.failures.saturating_add(1);
            s.interval = policy::delay(interval(), roll(), s.failures, Duration::ZERO);
            s.said = "could not start update check".into();
            s.said.clone()
        }
    }
}
pub fn start(m: &Mod) {
    std::sync::LazyLock::force(&LOADED);
    if off(m) {
        return say(m, "updates are off (no-update.txt)".into());
    }
    ask(&mut state(), false);
}
// A check includes the download. Only forward progress buys more time;
// repeated polls must not strand a player if the host never reloads us.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage { Checking, Ready, Written }

#[derive(Debug, PartialEq, Eq)]
enum Gate { Join, Announce, Wait }

fn gate(
    last: &mut Option<(Stage, Instant)>,
    now: Instant,
    stage: Option<Stage>,
) -> Gate {
    let Some(stage) = stage else { return Gate::Join };
    let Some((previous, since)) = last else {
        *last = Some((stage, now));
        return Gate::Announce;
    };
    if now.saturating_duration_since(*since) >= Duration::from_secs(10) {
        return Gate::Join;
    }
    if stage > *previous {
        *previous = stage;
        *since = now;
    }
    Gate::Wait
}

/// Only the saved last server, once the world is ready. Never block the
/// tick: it still needs to collect the check and install a verified update.
pub(crate) fn hold_autojoin(m: &Mod) -> bool {
    // Plain cargo builds, including --release, are for local use.
    if !cfg!(feature = "nui-release") || cfg!(debug_assertions) || BUILD == 0 {
        return false;
    }
    if off(m) || file().is_none() {
        return false;
    }
    let decision = {
        let mut s = state();
        let stage = if s.written {
            Some(Stage::Written)
        } else if s.install_failed.is_some() {
            None
        } else if s.waiting.is_some() {
            Some(Stage::Ready)
        } else {
            s.check.as_ref().map(|_| Stage::Checking)
        };
        gate(&mut s.join_wait, Instant::now(), stage)
    };
    if decision == Gate::Announce {
        crate::ui::notify(m, "Waiting for SixM to update before joining.", 4000);
    }
    decision != Gate::Join
}

#[cfg(test)]
mod join_tests {
    use super::*;

    #[test]
    fn announce_once_and_release_when_idle_or_stalled() {
        let mut last = None;
        let t = Instant::now();
        let check = Some(Stage::Checking);
        assert_eq!(gate(&mut last, t, None), Gate::Join);
        assert_eq!(gate(&mut last, t, check), Gate::Announce);
        assert_eq!(gate(&mut last, t + Duration::from_secs(9), check), Gate::Wait);
        assert_eq!(gate(&mut last, t + Duration::from_secs(10), check), Gate::Join);
        assert_eq!(gate(&mut last, t, None), Gate::Join);
    }

    #[test]
    fn allow_install_and_reload_but_not_endless_polls() {
        let mut last = None;
        let t = Instant::now();
        let mut at = |sec, stage| gate(&mut last, t + Duration::from_secs(sec), Some(stage));
        assert_eq!(at(0, Stage::Checking), Gate::Announce);
        assert_eq!(at(8, Stage::Ready), Gate::Wait);
        assert_eq!(at(14, Stage::Written), Gate::Wait);
        assert_eq!(at(20, Stage::Checking), Gate::Wait);
        assert_eq!(at(24, Stage::Written), Gate::Join);
    }
}

pub fn tick(m: &Mod, playing: bool) {
    let done = {
        let mut s = state();
        // Install runs with no check in flight. Don't let a later poll overwrite
        // recovery instructions or replace the remaining backup before restart.
        if s.install_failed == Some(InstallError::Recovery) { return; }
        if s.check.as_ref().is_some_and(JoinHandle::is_finished) {
            let t = s.check.take().unwrap();
            let manual = std::mem::take(&mut s.manual);
            Some((
                t.join().unwrap_or_else(|_| {
                    Err(Failure {
                        message: "check stopped".into(),
                        retry: Duration::ZERO,
                    })
                }),
                manual,
            ))
        } else {
            None
        }
    };
    let mut pending_notice = None;
    if let Some((result, manual)) = done {
        let disabled = off(m);
        let mut s = state();
        s.finished = Some(Instant::now());
        if disabled {
            s.waiting = None;
            s.apply_requested = false;
            s.install_failed = None;
            s.server_wait = Duration::ZERO;
            s.validator = None;
            s.failures = 0;
            s.interval = policy::delay(interval(), roll(), 0, Duration::ZERO);
            s.said = "updates are off (no-update.txt)".into();
            return;
        }
        let (mut note, notify) = match result {
            Ok(got) => {
                s.failures = 0;
                s.server_wait = Duration::ZERO;
                s.interval = policy::delay(interval(), roll(), 0, Duration::ZERO);
                s.validator = got.validator;
                let mut new = false;
                if let Some((b, dll)) = got.asset
                    && b > BUILD
                    && s.waiting.as_ref().is_none_or(|(had, _)| b > *had)
                {
                    s.waiting = Some((b, dll));
                    s.install_failed = None;
                    new = true;
                }
                (
                    s.waiting.as_ref().map_or_else(
                        || format!("no newer build advertised (running {BUILD})"),
                        |(b, _)| format!("build {b} ready; F9: update now to load it"),
                    ),
                    new || manual,
                )
            }
            Err(e) => {
                s.failures = s.failures.saturating_add(1);
                s.server_wait = e.retry;
                s.interval = policy::delay(interval(), roll(), s.failures, e.retry);
                (
                    format!(
                        "not checked: {}; retry in {}s",
                        e.message,
                        s.interval.as_secs()
                    ),
                    manual,
                )
            }
        };
        if let Some((b, _)) = s.waiting.as_ref()
            && !note.contains("ready")
        {
            note.push_str(&format!("; build {b} remains ready"));
        }
        let changed = s.said != note;
        s.said = note.clone();
        let apply = std::mem::take(&mut s.apply_requested) && s.waiting.is_some();
        drop(s);
        if changed || manual {
            m.log(&format!("update: {note}"));
        }
        if notify && !apply {
            pending_notice = Some(note);
        }
        if apply {
            install_waiting(m);
            return;
        }
    }
    // Never auto-swap while connected, including a check started before joining.
    let (ready, due) = {
        let s = state();
        (
            policy::auto_install(s.waiting.is_some() && s.install_failed.is_none(), s.check.is_some(), playing),
            s.check.is_none() && s.finished.is_some_and(|t| t.elapsed() >= s.interval),
        )
    };
    if ready && quiet(m) {
        install_waiting(m);
        return;
    }
    if let Some(note) = pending_notice {
        crate::ui::notify(m, &note, 8000);
    }
    if due {
        let mut s = state();
        if off(m) {
            s.waiting = None;
            s.validator = None;
            s.finished = Some(Instant::now());
            s.interval = policy::delay(interval(), roll(), 0, Duration::ZERO);
            return;
        }
        ask(&mut s, false);
    }
}

/// When this mod loaded (set by [`start`]).
static LOADED: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// Whether the game is settled enough to swap this DLL: the world is up, and a
/// while since this mod loaded. A swap unloads the old DLL and puts back what it
/// patched in the title; during start-up and loading the title's threads are
/// busy in that code (a game that crashed at launch with the mod in, and ran
/// without it, was the report; the cause is not proved).
fn quiet(m: &Mod) -> bool {
    crate::world::screen_faded_in(m) && LOADED.elapsed() > Duration::from_secs(60)
}

fn install_waiting(m: &Mod) {
    if off(m) {
        let mut s=state();
        s.waiting=None;
        s.apply_requested=false;
        drop(s);
        return say(m, "updates are off (no-update.txt)".into());
    }
    let waiting = {
        let mut s = state();
        if s.check.is_some() { None } else { s.waiting.take() }
    };
    let Some((build, dll))=waiting else { return };
    match install(&dll) {
        Ok(()) => {
            let mut s = state();
            s.install_failed = None;
            s.written = true;
            drop(s);
            say(m, format!("build {build} written to disk; waiting for the game to reload it"));
            crate::ui::notify(&m, &format!("SixM build {build} installed; reloading"), 6000);
        }
        Err(e) => {
            let mut s=state();
            s.waiting=Some((build,dll));
            s.install_failed = Some(e);
            let note = e.notice(build);
            s.said = note.clone();
            drop(s);
            m.log(&format!("update: {note}"));
            crate::ui::notify(m, &note, 12000);
        }
    }
}

fn manual(m: &Mod, apply: bool) -> String {
    let disabled = off(m);
    let mut s = state();
    if !disabled && s.install_failed == Some(InstallError::Recovery) {
        return s.said.clone();
    }
    if !disabled && apply && s.waiting.is_some() && s.check.is_none() {
        drop(s);
        install_waiting(m);
        return format!("sixm build {BUILD}: {}", state().said);
    }
    match policy::manual(disabled, s.check.is_some(), s.finished.map(|t| t.elapsed()), s.failures, s.server_wait) {
        policy::Manual::Disabled => {
            s.apply_requested=false;
            "updates are off (no-update.txt)".into()
        }
        policy::Manual::InFlight => {
            s.manual=true;
            s.apply_requested |= apply;
            if apply { "check running; will apply the verified update when ready".into() }
            else { "update check already running; result will be shown".into() }
        }
        policy::Manual::Wait(t) => format!("next manual check in {}s: {}", t.as_secs().saturating_add(1), s.said),
        policy::Manual::Start => {
            let note=ask(&mut s,true);
            s.apply_requested |= apply && s.check.is_some();
            if s.apply_requested { "checking now; will apply the verified update when ready".into() } else { note }
        }
    }
}

/// Waits for a check still running, before the DLL goes.
pub fn stop() {
    let check = state().check.take();
    if let Some(t) = check {
        let _ = t.join();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallError { Locate, Write, MoveAside, Restored, Recovery }

impl InstallError {
    fn notice(self, build: u32) -> String {
        let why = match self {
            Self::Locate => "its file wasn't found",
            Self::Write => "Windows didn't let it save the new file",
            Self::MoveAside => "another program is using the old file",
            Self::Restored => "the new file couldn't be put in place, the old one is back",
            Self::Recovery => return format!(
                "SixM build {build} is not installed, and the old file couldn't be put back. Close the game and reinstall SixM from its release page before you play again."
            ),
        };
        format!("SixM build {build} is ready but not installed: {why}. Close other programs that may use it, then press F9 and type: update now")
    }
}

/// Written beside it first, so a half-written file is never loaded.
fn install(dll: &[u8]) -> Result<(), InstallError> {
    install_at(&file().ok_or(InstallError::Locate)?, dll)
}

fn install_at(file: &std::path::Path, dll: &[u8]) -> Result<(), InstallError> {
    let new = file.with_extension("dll.new");
    std::fs::write(&new, dll).map_err(|_| InstallError::Write)?;
    let _ = std::fs::copy(file, file.with_extension("dll.previous"));
    if std::fs::rename(&new, file).is_ok() {
        return Ok(());
    }
    // A loaded DLL can sometimes be moved aside but not replaced directly.
    make_way(&new, file)
}

fn make_way(new: &Path, file: &Path) -> Result<(), InstallError> {
    move_with(new, file, |a, b| std::fs::rename(a, b))
}

fn move_with(new: &Path, file: &Path, mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>) -> Result<(), InstallError> {
    let aside = file.with_extension("dll.old");
    let _ = std::fs::remove_file(&aside);
    let aside = if aside.exists() { file.with_extension(format!("dll.old{}", std::process::id())) } else { aside };
    rename(file, &aside).map_err(|_| InstallError::MoveAside)?;
    if rename(new, file).is_err() {
        rename(&aside, file).map_err(|_| InstallError::Recovery)?;
        return Err(InstallError::Restored);
    }
    Ok(())
}

#[cfg(test)]
mod failure_tests {
    use super::{InstallError::*, install_at, move_with};
    use std::fs;

    #[test]
    fn distinguish_failed_write_and_each_rename() {
        let dir = std::env::temp_dir().join(format!("sixm-failure-{}-{}", std::process::id(), super::roll()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("sixm.dll");
        let new = file.with_extension("dll.new");
        fs::write(&file, b"old").unwrap();
        fs::create_dir(&new).unwrap();
        assert_eq!(install_at(&file, b"next"), Err(Write));
        fs::remove_dir(&new).unwrap();
        fs::write(&new, b"next").unwrap();
        for expected in [MoveAside, Restored, Recovery] {
            let result = move_with(&new, &file, |from, to| {
                if from == new || expected == MoveAside || (from != file && expected == Recovery) {
                    Err(std::io::ErrorKind::PermissionDenied.into())
                } else {
                    fs::rename(from, to)
                }
            });
            assert_eq!(result, Err(expected));
            let note = expected.notice(187);
            assert_eq!(note.contains("update now"), expected != Recovery);
            assert!(note.contains("not installed"));
            assert_eq!(fs::read(&new).unwrap(), b"next");
            if expected == Recovery {
                assert!(!file.exists());
                assert_eq!(fs::read(file.with_extension("dll.old")).unwrap(), b"old");
                assert!(note.contains("reinstall"));
            } else {
                assert_eq!(fs::read(&file).unwrap(), b"old");
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

/// Query status, check only, or explicitly request check and apply.
pub fn command(m: &Mod, arg: Option<&str>) -> String {
    match arg {
        Some("now") => manual(m, true),
        Some("check") => manual(m, false),
        _ => {
            let s = state();
            let status = match (&s.waiting, s.install_failed) {
                (Some((build, _)), Some(error)) => error.notice(*build),
                _ => s.said.clone(),
            };
            format!("sixm build {BUILD}: {status}")
        }
    }
}

#[cfg(test)]
mod setting_tests {
    use super::{OFF_FILE, keep_off};

    #[test]
    fn updates_turned_off_and_on_from_the_settings() {
        let dir = std::env::temp_dir().join(format!("sixm-no-update-{}", std::process::id()));
        keep_off(&dir, true).unwrap();
        assert!(dir.join(OFF_FILE).exists());
        keep_off(&dir, false).unwrap();
        assert!(!dir.join(OFF_FILE).exists());
        // On twice over is no error.
        keep_off(&dir, false).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(all(test, windows))]
mod install_tests {
    use super::make_way;

    #[test]
    fn a_dll_in_use_makes_way_for_the_new_one() {
        use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
        let dir = std::env::temp_dir().join(format!("sixm-way-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, new) = (dir.join("sixm.dll"), dir.join("sixm.dll.new"));
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/version.dll");
        std::fs::copy(system, &file).unwrap();
        let wide: Vec<u16> = file.to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: a system library, copied; it stays loaded to the test's end.
        assert!(!unsafe { LoadLibraryW(wide.as_ptr()) }.is_null());
        for text in ["new", "newer"] {
            std::fs::write(&new, text).unwrap();
            if std::fs::rename(&new, &file).is_err() {
                make_way(&new, &file).unwrap();
            }
            assert_eq!(std::fs::read(&file).unwrap(), text.as_bytes());
            assert!(!new.exists());
        }
        // With nothing to put there the old one stays.
        assert!(make_way(&new, &file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"newer");
    }
}
