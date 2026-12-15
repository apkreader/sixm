use serde_json::{Value as Json, json};
use sixm_script::{Limits, Vm};

const CLIENT: &str = include_str!("../../../apps/sixm-server/resources/voice/client.luau");

/// The voice client with 9 players besides "Me" (1) standing 2 m apart, of
/// whom `on[id]` talk; only the talking list's messages are kept.
fn vm() -> Vm {
    let vm = Vm::new("voice", Limits::CLIENT, |_| {}).unwrap();
    vm.load("fixture", r#"
        clock, sent, notes, talk, placed = 0, {}, {}, {}, true
        people = {{id=1, name="Me", pos={x=0, y=0, z=0}}}
        for i = 2, 10 do table.insert(people, {id=i, name="P" .. i, pos={x=(i - 1) * 2, y=0, z=0}}) end
        function now() return clock end
        function me() return {id=1, name="Me"} end
        function players() return people end
        function player(id)
            local p = people[id]
            if p and id == 1 then return if placed then {id=1, name="Me", pos=p.pos, heading=0} else {id=1, name="Me"} end
            return p
        end
        function IsNuiReady() return true end
        function SendNUIMessage(m)
            if string.sub(m.type, 1, 14) == "sixm-voicelist" then table.insert(sent, m) end
            return true
        end
        input = {action_pressed=function() return false end, action_key=function() return nil end}
        voice = {talking=function(id) return id ~= nil and talk[id] == true end}
        ui = {notify=function(t) table.insert(notes, t) end}
        function net.emit() end
        function names()
            local m = sent[#sent]
            if m.type ~= "sixm-voicelist" then return m.type end
            local out = {}
            for _, r in m.list.rows do table.insert(out, r.name .. (if r.on then "" else "~")) end
            return {out, m.list.more}
        end
    "#).unwrap();
    vm.load("script", CLIENT).unwrap();
    vm
}

fn at(vm: &Vm, clock: f64, change: &str) -> Json {
    vm.load("change", &format!("clock = {clock}; {change}")).unwrap();
    let errors = vm.fire("tick", &[]);
    assert!(errors.is_empty(), "{errors:?}");
    vm.eval("return names()").unwrap()
}

#[test]
fn newest_on_top_six_at_most_and_the_queue_comes_in_on_top() {
    let vm = vm();
    assert_eq!(at(&vm, 0.0, "talk[3] = true"), json!([["P3"], 0]), "on by default; never me");
    assert_eq!(at(&vm, 0.3, "talk[1] = true; talk[5] = true"), json!([["P5", "P3"], 0]), "newest on top; I am not on it");
    at(&vm, 0.6, "talk[2] = true; talk[4] = true; talk[6] = true; talk[7] = true");
    assert_eq!(at(&vm, 0.9, "talk[8] = true; talk[9] = true"), json!([["P7", "P6", "P4", "P2", "P5", "P3"], 2]), "six; two wait");
    // P3 stops: dimmed in place, then gone; the first waiting (P8) comes in on top.
    assert_eq!(at(&vm, 1.2, "talk[3] = false"), json!([["P7", "P6", "P4", "P2", "P5", "P3~"], 2]));
    assert_eq!(at(&vm, 2.8, ""), json!([["P8", "P7", "P6", "P4", "P2", "P5"], 1]));
    // Back within the grace: same place, not on top.
    at(&vm, 3.1, "talk[5] = false");
    assert_eq!(at(&vm, 3.4, "talk[5] = true"), json!([["P8", "P7", "P6", "P4", "P2", "P5"], 1]));
    // One waiting who stops before their turn never shows.
    assert_eq!(at(&vm, 3.7, "talk[9] = false"), json!([["P8", "P7", "P6", "P4", "P2", "P5"], 0]));
}

#[test]
fn sent_only_when_it_changes_and_hidden_when_empty_or_off() {
    let vm = vm();
    at(&vm, 0.0, "talk[2] = true");
    let count = || vm.eval("return #sent").unwrap();
    let before = count();
    at(&vm, 0.3, "");
    at(&vm, 0.6, "people[2].pos = {x=2.2, y=0, z=0}");
    assert_eq!(count(), before, "nothing moved a whole metre: nothing sent");
    assert_eq!(at(&vm, 0.9, "people[2].pos = {x=2, y=0, z=40}"), json!([["P2"], 0]));
    assert_eq!(vm.eval("return sent[#sent].list.rows[1].d").unwrap(), json!(40), "how far, height counted");
    // Stops: dimmed, then hidden.
    at(&vm, 1.2, "talk[2] = false");
    assert_eq!(at(&vm, 3.0, ""), json!("sixm-voicelist-hide"));
    let hidden = count();
    at(&vm, 3.3, "");
    assert_eq!(count(), hidden, "hidden once");
    // Off for the session: hidden, and nothing comes while it is off.
    at(&vm, 3.6, "talk[4] = true");
    vm.command("voicelist", 0, &["off".into()], "voicelist off").unwrap().unwrap();
    assert_eq!(vm.eval("return sent[#sent].type").unwrap(), json!("sixm-voicelist-hide"));
    let off = count();
    at(&vm, 3.9, "talk[6] = true");
    assert_eq!(count(), off);
    assert_eq!(vm.eval("return notes[#notes]").unwrap(), json!("Talking list is off until /voicelist on."));
    vm.command("voicelist", 0, &["on".into()], "voicelist on").unwrap().unwrap();
    assert_eq!(at(&vm, 4.2, ""), json!([["P6", "P4"], 0]));
}

#[test]
fn not_while_this_player_is_nowhere() {
    let vm = vm();
    at(&vm, 0.0, "talk[2] = true");
    assert_eq!(at(&vm, 0.3, "placed = false"), json!("sixm-voicelist-hide"));
    assert_eq!(at(&vm, 0.6, "placed = true"), json!([["P2"], 0]));
}
