# Third-party notices

SixM's workspace specifies GPL-3.0-or-later. Read the [project licence](../../LICENSE).

- The wanted level and police targeting calls were checked against the local LAW
  catalog and [Kerosene's wanted level research](https://kerosene.gg/research/player/wanted-level/).
- The Free Roam shop handler was identified using LeonidaPedia's
  [World Shops](https://www.leonidapedia.wiki/code/app?p=worldshops) index.
  [Hair and facial hair item IDs](../../mods/sixm/src/barber.rs) were checked
  against the [Kerosene wardrobe database](https://kerosene.gg/research/database/wardrobe/).
- The native catalogue incorporates GTAVI-Native-Database material. See its [MIT licence](../../crates/larp-mod-api/natives/LICENSE) and the [generated reference](../../crates/larp-mod-api/natives/reference/README.md).
- The game's own HUD notices ([game notice module](../../mods/sixm/src/game_notice.rs)) use the addresses, record sizes and field offsets of [VISE](https://github.com/letilav0/VISE)'s native Game UI bridge for build 1.0.2.1, by letilav0, under the [MIT licence](../../mods/sixm/VISE-LICENSE). The game's own prompts, interactions, list menu and the race display's look ([game prompt](../../mods/sixm/src/game_prompt.rs), [game interaction](../../mods/sixm/src/game_interaction.rs), [list menu](../../mods/sixm/src/list_menu.rs), [race HUD](../../mods/sixm/src/ui/race_hud.rs)) follow VISE too.
- The list menu's natives and their arguments were also read from [vise-skate](https://github.com/xdyujx/vise-skate) by xdyujx, under the [MIT licence](../../mods/sixm/VISE-SKATE-LICENSE) (its plugin code; not its Apache-2.0 `runtime/`).
- Browser UI ships jQuery 3.6.0 with its MIT notice in the [bundled source](../../crates/sixm-nui-host/src/jquery-3.6.0.min.js).
- Some of SixM is ported from [GotTwoApples](https://github.com/TideOPL/GotTwoApples) by TideOPL (GPL-3.0-or-later): among it the Docker files, the server list's limits, how the interface finds the presents and the command queue of a game already running, the brightness it draws at on HDR back buffers, and keeping key messages from the game's window procedure while SixM holds the input. Such code names its source in its file's header, including the [Dockerfile](../../apps/sixm-server/docker/Dockerfile), [overlay crate](../../crates/sixm-egui) and [game input module](../../mods/sixm/src/game_input.rs). Preserve those notices when distributing changes.
- The [overlay crate](../../crates/sixm-egui) uses egui; its dependency and font licences are separate from SixM's licence.

### Embedded server storage
rusqlite 0.43.0 and libsqlite3-sys 0.40.0 (MIT); SQLite 3.54.1 (public domain).
hashlink 0.12.3, fallible-iterator and fallible-streaming-iterator (MIT or Apache-2.0).
Include the dependency notices in binary distributions.
