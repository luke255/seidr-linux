# SHR notes: shared queues, one queue per person, Listening now

Written from Android 1.21.0. Existing apps must read what Linux writes, so names, prefixes and fields are exact.

## JSON rules (kotlinx.serialization)
- Unknown fields are ignored; fields equal to their default are left out. Linux may write defaults or omit them.
- **Nullable fields without a default must be written as `null`**, never omitted (the reader rejects the whole note):
  `add.after`, `move.after`, `go.key`, `skip.from`. Beware serde's `skip_serializing_if`.
- Sealed types carry `"type"`. **An unknown type makes the whole note or frame unreadable**: never add an op without a new version.
- All times are ms since 1970 on the writer's clock; positions are ms; song `duration` is seconds.
- Enums: repeat 0 off, 1 one, 2 all. playback 1 idle (default when omitted!), 2 buffering, 3 ready, 4 ended.

## `Seidr: Listening` (public playlist, no prefix, plain JSON comment)
`{"v":1,"devices":{"<Connect device id>":{"n":name,"k":kind,"o":{"k":kind,"n":name?},"s":songId,"p":playlistId,"st":"play|pause|stop","pos":ms,"at":ms,"u":ms,"j":1}}}`
- Required: `n`, `k`, `o.k`. Defaults: `st` stop, numbers 0. `k`: phone tv headset speaker group computer.
- `o.k`: headphones, bluetooth, car, or a Cast device's kind (speaker, group, tv) with its name.
- Constants: paused 10 min, grace 60 s, entries kept 24 h, settle 700 ms, position slack 5 s, poll 30 s, gather 300 ms.
- Client name (`c=`) must be `seidr`: readers match the server's playerName to it to drop duplicates.

## `Seidr: Queue`, shared (public playlist per device, only while sharing)
Comment `seidr1:` + standard padded Base64(gzip(UTF-8 JSON)); max 2,000,000 bytes unpacked. ShareNote `{v=1, ask?, room?}`:
- Ask: `session`* `device`* `toUser`* `toDevice`* `kidOf` `ops`[{`n`,`o`}] `beat` `key`
- Room: `device`* `members` `state` `beat` `key` `rev` `tag` `played`[{`k`,`s`,`c`}] `movedTo`
- Member: `session`* `user`* `device`* `kid`=false `ok`=true `ack`=0 `no`{`n`,`why`: signal|approval} `since`=0
- State: `entries` `index` `positionMs` `at` `durationMs` `play` `playback`=1 `repeat` `shuffle` `volume` `maxVolume` `volumeSteps`
- QueueEntry: `key`* `songId`* `title`* `artist` and `album` (always write both) `albumId` `artistId` `coverArt` `duration` `user`
  `ctxIndex`=-1 `ctxName` `ctxPlaylist` `ctxArt` `trackGain` `albumGain` `by`. Key is `<songId>|<base-36 counter>`; the id is what comes before `|`.
- Ops (`type`): `set`{entries,positionMs=0,shuffle?} `add`{after,entries} `move`{keys,after} `rm`{keys} `go`{key,positionMs}
  `skip`{next,from} `play`{play} `repeat`{mode} `shuffle`{on} `vol`{volume,step=0}
- `key` is the Base64 of the device's P-256 public key, X.509 SubjectPublicKeyInfo DER. (* = required)
- Constants: window 10 before / 80 after; set 200; kid 3 waiting; plays 60; quiet 8 min, member 60 min; list gone 6 s; ask 2 min;
  ack 15 s; beat 60 s; tick 3 s; gather 250 / 40 ms; lazy server copy 10 s; retry 2 s; read 20 s / 4 s / 45 s; movedTo kept 10 s, 15 tries of 1 s.

## `Seidr: Queue`, own devices (private playlist per device)
Comment `seidr-own1:` + Base64(gzip(JSON)); max 4,000,000 bytes. Same name on purpose, so older versions hide it.
- OwnNote: `device`* `name`* `kind`* `rev`* `hold` `ask` `v`=1. `rev` = max(last + 1, clock).
- Hold: `chosen`* `state`* (as above) `until`* `through` (Peer: `id`* `name`* `hosts`* [] `port`* 0 `kind` `cast`) `members` `acks`{session: n}
- OwnAsk: `to`* `session`* `ops` `beat`
- Constants: 50 before / 450 after; set 450; watched 3 min; ack 50 s; unanswered play 12 s; linger 2 min; direct note stands 10 s;
  gather 200 ms; retry 3 s; read 20 s / 4 s / 45 s; last 8 visits' acks. Device id ties compare as strings (UTF-16 order; ids are UUIDs).

## Direct lines
Connect's frames (see CON: length-prefixed, zlib deflate, AES-GCM, direction and sequence in the AAD), other handshakes. Blob = u16 length + bytes, max 1024.
- **SLS1** (already in): guest sends `SLS1`, blob session, blob nonce(16); host answers `SLS1`, blob nonce(16).
  Key = HMAC-SHA256(ECDH, join("seidr-share/session", session, cNonce, hNonce)); join prefixes each part with its u32 big-endian length.
- **SLB1** (Bluetooth, strangers): each side sends `SLB1`, blob public key, blob nonce(16). Key as above with session "met"; salt with "places".
- Then `{"type":"knock",user,places,ask?}` and `{"type":"here",user,id,name,kind,places}`; in the queue `{"type":"shared","note":…}`; goodbye
  `{"type":"ended","reason":"left"}`, then wait 2 s. Until a stranger is trusted, frames are max 256 KiB (2 MiB unpacked).
- Own devices: `{"type":"own","note":…}` after a `hello` with `visit:true`, protocol version 6.

## Bluetooth on Linux
- Service data UUID `7d1f6a52-3c0e-4b7b-9a53-5e1dd75e1d72`, 10 bytes: version, PSM low byte, 8-byte tag. 3 + 18 + 10 = 31 bytes: nothing else fits.
- D-Bus (org.bluez): LEAdvertisingManager1 to advertise; Adapter1 SetDiscoveryFilter + StartDiscovery (Transport le, DuplicateData) and
  Device1.ServiceData to scan. Keep Device1.AddressType: phones use random, changing addresses.
- L2CAP connection-oriented channels have no D-Bus API: AF_BLUETOOTH sockets, LE address type, security low, PSM bound as 0 (kernel picks 0x80-0xFF).
- To prove on hardware first: legacy (not extended) adverts reach Android; writes longer than the peer's MTU must be split; connecting while
  discovery runs can fail on some adapters (stop scanning, dial, resume); advertising and scanning together; both directions with Android 12+.
- Flatpak: `--system-talk-name=org.bluez`, `--allow=bluetooth`, `--share=network`. No portal. Flathub may ask why.

## State and other areas
- CON: device id, long-term key, mDNS (any account's devices for "near"), RemotePlayer, moving music, members/requests in State, HostVolume.
- PLY: queue, scrobble rule, shuffle, hidden queue, saved queue. ACC: accounts, picker, kids' lists, clean mode, avatars, settings sync.
- LIB: event stream, Home, playlist and album pages, listing without other people's private lists. SYN: hidden lists never sources; pending plays.

## Traps in the comments
- Blank and ring a list before deleting it: a deleted one cannot be rung. Write the status list before reportPlayback.
- Identity is always the playlist's owner. Usernames compare trimmed, ignoring case.
- One missing listing proves nothing: confirm twice. Read playing state before letting go of a device, as that pauses it.
- Acknowledge own ops before carrying them out: what they do comes back round. Duplicate keys can occur in another device's queue.
- Clear up earlier leftovers before making anything new. Bluetooth sockets have no read timeout.

## Tests to turn into shared vectors
ListeningRulesTest, ShareRulesTest and OwnRulesTest in full (all pure): listeners, cards, until, withDevice, window, byKey, placeAfter, kidPlace, kidMayAdd,
owed, advert, places, decide, took. Add encoded notes from a real Android 1.21 (gzip bytes differ, so compare decoded JSON), and SLS1/SLB1 with fixed keys and nonces.

## Looks like a bug, or disagrees
1. `v` is left out when it equals the writer's own default, so a future version 2 would be read as 1 (the Hello version had this bug). Linux should always
   write `v`; Android needs `@EncodeDefault` or a new prefix before any version 2.
2. A request to join that arrives while the app is in front never notifies if the app is then left; JoinRequests.kt's comment says it is "still in the notification".
3. Home shows the people button if any listener is joinable, near or not; the dialog can then say there is nobody to join.
4. A kid's add that breaks the limits at the host (a race) is dropped with no refusal sent, unlike unapproved or no-signal songs.
5. "<name>'s phone has no signal" also shows when the host is a TV (and now a computer).
6. Comments: Listening.kt says the opt-out is in Settings, Library (now Now Playing's menu); 1.17's changelog says join from anywhere (near only since 1.18).
