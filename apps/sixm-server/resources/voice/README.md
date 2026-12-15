# SixM Voice

A native SixM port of pma-voice's optional-resource model, not a drop-in
FiveM script or a TeamSpeak plugin. No extra client install or voice port.

- On a new server, init installs voice alongside the other default resources.
- On an existing server, upgrade the server executable and copy this folder
  to the server's configured resources directory. Do not overwrite a custom policy.
- In the server console: start voice, stop voice, or restart voice.
- Set autostart = false in resource.toml to leave voice off at boot.
- Players hold N to talk (or the key they choose in Settings), use /voice for settings and
  /voicerange whisper, /voicerange normal, or /voicerange shout.
- Hot mic is off by default. Enable it in Voice chat settings, bind Hot mic on / off,
  or use `voice hotmic on` in F9 (use `off` to stop, or omit to toggle).
  HOT MIC means listening; SENDING means speech is going out. Menus do not mute it.
  Switching windows or losing the indicator closes automatic capture. Holding
  talk sends even quiet sounds. Speech detection can mistake background sounds for speech.
- The default ranges are 8, 30 and 60 metres. Edit the [voice] table and
  restart the resource to configure them. Each new session starts in normal mode.

Players see who is around them and inside their range with F11 (or the key
they choose in Settings) or /voicemap: a small map in the corner that turns
with them, lights whoever is talking, and lists the nearest. It only draws;
it takes no focus and no input. The server tells each player their range when
they change it, or when the map asks. It needs SixM's browser UI (WebView2). On
an older client it opens only with /voicemap, keeps north up and does not
show who is talking. An existing
server gets it only once this whole folder is copied over the old one: `init`
leaves files that are already there.

Whoever a player hears talking is listed in the top right corner, newest on
top, with how far they are: at most six, the rest waiting their turn ("+N
talking"), each coming in on top when a place frees up. Someone who stops stays
dimmed for a moment and goes. It is on by default; /voicelist turns it off or on
for the session. It never shows the player themselves, nor anyone they muted,
and it needs SixM's browser UI too.

Players mute someone with the microphone next to their name in the player list
(needs the `roster` resource), or with `voice mute <id>` in F9. It is theirs
alone: the one muted is not told, and it ends with the session.

The server owns range, same-zone routing, rate limits, and switching the
relay on and off. SixM's native backend owns capture, playback, and player
preferences; Luau has no raw audio access and no way to re-enable a muted
microphone. Nothing records audio. Clients older than 129 that already
support SixM voice keep normal push-to-talk on upgraded servers. Build 129+
does not open audio on a server that does not advertise this resource.

This first port implements proximity modes and voice channels; it does not
yet implement pma-voice's calls, a radio key of its own, or its FiveM
scripting API. Build 130 uses wideband Opus in the same bounded datagram as the legacy
fallback. Only clients that advertise the decoder receive the enhancement;
older players can still use the previous 8 kHz audio.

## Channels

Another server resource (a radio, a phone) puts a player on a channel, a whole
number, with `emit("voice:join", id, channel)` and takes them off with
`emit("voice:leave", id, channel)`. A player's own client cannot send these.
Within the voice resource they are `voice.join` and `voice.leave`.

- Everyone on the channel hears everyone else on it in the same zone, at any
  distance, whatever range mode the talker is in. The client does not lower
  the volume with distance, so a far member is heard at normal level.
- A listener still hears at most 8 talkers at once, the nearest. A talker on a
  channel counts at their real distance, so a busy channel does not push out
  people standing next to you, and people next to you can crowd out a far
  channel member.
- Someone in range who is also on the channel hears each frame once.
- The range map (F11) shows only people near you, so someone heard over a
  channel from further away is not drawn on it, and never counts as inside
  your range.
- A channel does not cross zones, and a player is on at most 8 channels.
- Anyone whose position the server does not know yet neither reaches nor
  hears anyone, channel or not.
- There is no radio key: being on a channel means the others hear your normal
  talk key. Your resource decides who may join.
- Channels end when the voice resource stops or restarts, and when the player leaves.
  A resource that stops does not take its players off their channels.

Reference: https://github.com/AvarianKnight/pma-voice
