//! larp_freemode: free roam in the world, without the story's missions.
//!
//! Drop `larp_freemode.dll` in larp's mods folder (`%LOCALAPPDATA%\larp\mods`)
//! and start larp with mods on (`run-larp.ps1 -Mods`); take it out for the
//! story.
//!
//! How: the story is one script, `story000`, which the game mode runs and
//! which must stay (ended, the title loads the story again at its next
//! scene). Everything else it does, it does as scripts of their own it
//! starts: on a new game the opening mission, which brings the world up
//! (streaming, the camera, the world's drawing); from a save, the scripts
//! that load it (four on the save tried, 2026-12-07). So every script the
//! story starts is let run until the world is up (the loading screen seen
//! up, then down for a moment). The shop event handler may keep running
//! or start later. Missions are asked to exit and cannot start again.
//! The story's mode also runs on the
//! title's bare content (lighter).
//!
//! **Story mode** is opt-in: with `story.txt` in the mod's data folder
//! (`mod freemode story on`, or `story on` in sixm's console) the mod does
//! nothing but say so, and the game's story runs as it does. Read at load
//! only: scripts once ended cannot be started again.
//!
//! `LARP_FREEMODE_EXIT_AFTER` (seconds) ends them after a fixed time
//! instead; `LARP_FREEMODE_ALLOW` (name hashes in hex, comma separated)
//! lets those scripts start and run whenever; `mod freemode` tells what the
//! mod did.

use larp_mod_api::{Mod, larp_mod};

mod markers;
mod roam;

larp_mod!("freemode", main);

/// `mod freemode story on|off`, for the next start.
fn set_story(m: &Mod, on: bool) -> String {
    let file = m.data_dir().join("story.txt");
    let done = if on {
        std::fs::create_dir_all(m.data_dir()).and_then(|()| std::fs::write(&file, "story mode is on; delete this file for free roam
"))
    } else if file.exists() {
        std::fs::remove_file(&file)
    } else {
        Ok(())
    };
    match done {
        Ok(()) => format!("{} from the next start", if on { "story mode" } else { "free roam" }),
        Err(e) => format!("not changed: {e}"),
    }
}

fn main(m: Mod) {
    let story = m.data_dir().join("story.txt").exists();
    // What this game started as, for sixm.
    let _ = std::fs::create_dir_all(m.data_dir());
    let _ = std::fs::write(m.data_dir().join("active.txt"), format!("{} {}", std::process::id(), if story { "story" } else { "free" }));
    if story {
        let replier = m.clone();
        m.on_command("freemode", move |line| {
            let said = match line.split_whitespace().collect::<Vec<_>>()[..] {
                ["story", on @ ("on" | "off")] => set_story(&replier, on == "on"),
                _ => "story mode: the story runs (`mod freemode story off` for free roam next start)".to_owned(),
            };
            replier.reply(&said);
        });
        m.log("story mode: the story is left running (story.txt)");
        return;
    }
    m.bare_content(true);
    let logger = m.clone();
    m.on_script_start(move |hash| roam::may_start(&logger, hash));
    let ticker = m.clone();
    m.on_tick(move || roam::tick(&ticker));

    let replier = m.clone();
    m.on_command("freemode", move |args| {
        if let ["story", on @ ("on" | "off")] = args.split_whitespace().collect::<Vec<_>>()[..] {
            return replier.reply(&set_story(&replier, on == "on"));
        }
        replier.reply(&roam::said());
    });
    m.log("on: the story's missions will be off (new game or save), on the bare content");
}
