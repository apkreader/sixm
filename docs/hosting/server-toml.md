# server.toml

[Set up a server](../../apps/sixm-server/HOSTING.md) · [Console](admin.md) · [Updates](updates.md)

Edit the file in the working folder, then restart. A matching command-line flag wins.
Use `--config other.toml` to select a different file; it must exist. Unknown keys
stop startup. Put top-level settings **before** `[list]`, `[fluxer]` and `[admin_tag]`.

Defaults below mean **key omitted**. The [template](../../apps/sixm-server/server.toml)
written by `sixm-server init` makes three important choices: home, **32** players
and its own placeholder name. With no arguments, an interactive first start
without a file asks for visibility and name, then writes the setup.

## Top level

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `who` | string | unset unless listing is enabled | `"home"` for local discovery, `"friends"` or `"private"` (the same) for invites without a public listing, `"everyone"` for invites and listing. These control discovery and reach, not a player allowlist. | `"friends"` |
| `open_port` | boolean | true | true/false: ask the router for a mapping in friends or everyone mode without a public override. False does not turn off introductions. | `false` |
| `introduce` | boolean | false | true/false: act as an introducer for other servers. Leave off for normal hosting. | `false` |
| `bind` | string | all IPv4 interfaces, UDP 30120 | Local address or resolvable host, optional port 0–65535 (0 lets the system choose). Without a public override a busy nonzero port can move up by at most nine. | `"localhost:30120"` |
| `max_players` | integer | 64 | Nonnegative, fits the host's unsigned pointer size and TOML integer (0 admits nobody). Use 1–1024 for the supplied list. | `32` |
| `same_build` | boolean | true, or false when `min_build` is set | true: only games on this server's build get in; a game on another build, newer or older, changes to it by itself and joins again. False lets other builds in by the two settings below. See [updates](updates.md). | `false` |
| `min_build` | integer | server BUILD | 0–4294967295, capped at this server's build. Zero disables the build check only. Setting it turns `same_build` off unless that is set too. | `0` |
| `old_builds` | string | `"warn"` | `"warn"` privately or `"refuse"` clients below the minimum or without a build. Says nothing while `same_build` is on. See [updates](updates.md). | `"refuse"` |
| `welcome` | string | empty | Private stock chat greeting at join. | `"Welcome, {name}!"` |
| `name_filter` | boolean | false | Enable additional whole-word refusals from `names.txt`. | `true` |
| `first_join` | boolean | false | true/false: require unique saved character names across both modes. | `true` |
| `time` | string | `"12:00"` | Initial clock, hour 0–23 and minute 0–59 separated by a colon. | `"18:30"` |
| `minute_ms` | integer | 2000 | 0–4294967295 real milliseconds per game minute; 0 freezes time. | `3000` |
| `weather` | string | cycle | Blank or `"cycle"` for shared changes; `"none"` for local weather. Otherwise a name or `0x` hex value up to FFFFFFFF. Names are hashed, not checked against a list. | `"rain"` |
| `ambient` | boolean | true | true/false: game pedestrians and traffic. With `false`, parked cars already there are cleared too. | `false` |
| `wanted` | boolean | true | true/false: free roam wanted levels and police (`--no-wanted` turns them off). Players in one shared car share their stars. Never during races. With `false`, or with games and servers from before wanted levels, the police never come. | `false` |
| `traffic` | number | 0.6 | Free roam traffic cap, 0 to 1 (`--traffic`). | `0.5` |
| `people` | number | 1.0 | Free roam pedestrian cap, 0 to 1 (`--people`). Both caps need updated clients and servers. `ambient = false` overrides them. | `0.8` |
| `resources` | string | `"resources"` | Resource directory path. A missing folder means no resources, including chat. | `"resources"` |
| `update_resources` | boolean | true | true/false: a newer build updates the default resources it ships, except files you changed ([Updating a server](updates.md#the-default-resources)). false: it only adds missing files, as before. | `false` |
| `key` | string | `"sixm-server.key"` | Server identity file path, created if missing. Keep it private and stable. | `"sixm-server.key"` |

## Listing

The optional `[list]` table defaults to the values below. Use the short spelling
inside the table: for example, write `story = true`, not `list.story = true`.
Text limits here are those of the [included list](../../apps/sixm-list/lib/listing.js),
not TOML limits. It trims text, removes control characters and cuts lengths in
UTF-16 units.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `list.enabled` | boolean | false | true/false: legacy switch. True implies everyone when no explicit visibility is set. Prefer `who`. | `false` |
| `list.site` | string | built-in public list | List site URL for a listed start; blank uses the built-in list. | `"https://example.com"` |
| `list.name` | string | `"a sixm server"` | Nonempty listing title, cut to 48. | `"example.com"` |
| `list.description` | string | `""` | Optional text, cut to 300. | `"Free roam"` |
| `list.tags` | string array | `[]` | Commas split tags too. The list lowercases and keeps up to eight nonempty tags of up to 20 each. Allow room for automatic mode and first-join tags. | `["casual", "au"]` |
| `list.public` | string | unset; list uses heartbeat source | External host with optional port. Host: 1–253 ASCII letters, digits, dots, hyphens or colons. Listed port 1–65535; omitted or 0 uses listening port. Blank means unset. | `"example.com:30120"` |
| `list.story` | boolean | false | true/false: separate listings and counts for free roam and story (zone 1). This changes the listing, not the chat resource's zone logic. | `true` |

`--list` alone overrides file visibility with everyone. An explicit `--who`
other than everyone turns listing off. A file setting for `list.site` isn't
applied when starting unlisted: set visibility in the file and restart if
you want a custom list.

## Fluxer sign-in

The optional `[fluxer]` table. With `required = false` the server neither asks for nor uses a pass. A server needs no Fluxer secret: it checks the
pass a signed-in player's game sends against the server list's key, built into
sixm. A `secret` key in this table stops startup. See
[Fluxer sign-in](../../apps/sixm-server/HOSTING.md#fluxer-sign-in).

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `fluxer.required` | boolean | false | true/false: let in only players signed in with Fluxer. Others are refused with a reason that starts `Fluxer sign-in required:`, and the listing gets a `fluxer-required` tag. Players play under their Fluxer display name, or their username when that one is empty or blocked, not the name chosen in the game. Same as `--fluxer-required`. | `true` |
| `fluxer.trust` | string array | `[]` | Public keys of other signers (64 hex digits each) whose passes are taken too. The server list's passes are always taken. A signer can also vouch for your admins' accounts, so only add one you trust that far. Same as `--fluxer-trust`. | `["<64 hex digits>"]` |

[Settings reader](../../apps/sixm-server/src/config.rs) · [Startup defaults](../../apps/sixm-server/src/main.rs) · [Visibility](../../apps/sixm-server/src/reach.rs)

## Admin tags in chat

The optional `[admin_tag]` table: the tag an admin's chat lines and nameplate
show before their name, as `[Admin] Ann: hello`. It needs the
[chat](../../apps/sixm-server/resources/chat/server.luau) resource. Each admin
can change their own tag with `/tag` in chat (word, colour, bold, or hide it);
that is kept, and `/tag reset` goes back to these settings. A colour the server
can't read or a word that is empty or too long stops startup.

**When you upgrade:** tags are on by default, without this table. Every player
is then sent which players are admins, and sees it on their chat lines and on
their nameplates wherever they are, not only once they speak or come near.
To keep admins unmarked, add `[admin_tag]` with `enabled = false` before
starting the new server, or have each admin type `/tag off`.

| Key | Type | Default | Allowed values and effect | Example value |
| --- | --- | --- | --- | --- |
| `admin_tag.enabled` | boolean | true | true/false: admins' lines show a tag. With false there are none, and `/tag` says so. | `false` |
| `admin_tag.text` | string | `"Admin"` | The word in the tag, 1-16 characters on one line. | `"Dev"` |
| `admin_tag.color` | string | `"red"` | `red`, `orange`, `yellow`, `green`, `blue`, `purple`, `pink`, `white`, `grey`, or `"#rrggbb"`. | `"#3080ff"` |
| `admin_tag.brackets` | boolean | true | true: `[Admin]`. false: `Admin`. An admin's `/tag brackets on` or `off` changes it for every admin and is kept over this; `/tag brackets default` goes back to it. | `false` |
| `admin_tag.bold` | boolean | false | true: the tag is bold (the plain text overlay, without the browser helper, shows the colour only). | `true` |

## A welcome message and your own blocked names

`welcome` is one line of up to 160 characters, for example
`"Welcome, {name}! Join our Discord."`. Only the new player reads it, in the
chat, each time they join. `{name}` becomes their name. It needs the stock chat.

To block more names than SixM already does, make a file `names.txt` beside the
settings file with one word per line (letters and digits, what follows a `#` is
ignored), then set `name_filter = true`. A name with one of these words is
refused, and the player can choose another.

- Whole words only: `test` blocks `test` and `My_Test`, but not `contest`.
- Capitals, repeated letters and digits used as letters count as the same:
  `test` also blocks `T33ST`.
- If the filter is on and the file is missing or has a mistake, the server
  doesn't start and says why.

In the server window, `rules` shows what is on, and `rules reload` reads both
again without a restart. With a mistake in them, the old ones stay. Players who
are already here are not affected.

### Resource database
Optional [database] settings and limits: [database guide](../modding/database.md).
