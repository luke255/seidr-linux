# CON: Connect, signing in a device, signed-out screen, host volume, Cast

Source: `connect/ConnectProtocol.kt` (rules at its top), `Connect.kt`, `ConnectSession.kt`, `cast/*`. All integers big-endian.

## mDNS `_seidr._tcp`, instance `Seiðr <first 8 of id>`, port from SRV
TXT (UTF-8): `id` UUID; `n` name, trimmed, max 60 characters; `k` kind; `a` account tag (12 hex), if signed in and key ready;
`g`=`1` if picker up, "Let anyone play here" on, or no accounts at all; `u`=`1` if signed in and picker not up (even without `g`); `h` numeric address, emulators only (dial it first).
Mine = my tag equals `a` (then use SLC2, even if `g=1`). Guest = `g=1` and not mine (use SLG1).

## Keys
`user` = username trimmed, lowercased. `join(parts)` = for each: u32 length + bytes (labels included).
- account = PBKDF2-HMAC-SHA256(password = lowercase hex of SHA256(utf8 password), salt = `seidr-connect/2` + 0x00 + user, 600000, 32 bytes)
- loginId = SHA256(`seidr-login` 0x00 user 0x00 password). Local only, never sent.
- tag = first 6 bytes of HMAC-SHA256(account, `tag`), hex
- own session key = HMAC(account, `session` + cNonce + hNonce) (plain concatenation, no lengths)
- P-256. Public keys = X.509 SubjectPublicKeyInfo DER (91 bytes, uncompressed); stored private = PKCS8; shared = raw 32-byte ECDH X
- commit = SHA256(join(`seidr-guest/commit`, hNonce, cKey, hKey))
- guest key = HMAC(shared, join(`seidr-guest/session`, cKey, hKey, cNonce, hNonce))
- code = first 4 bytes of SHA256(join(`seidr-guest/code`, cKey, hKey, cNonce, hNonce)) as u32 mod 1000000, `%06d`
- share key = HMAC(shared, join(`seidr-share/session`, session, cNonce, hNonce)); for SLB1 `session` is `met`, and `places` gives the salt
- pinning fingerprint = first 16 bytes of SHA256(public key), hex, stored by device id

## Handshakes (c = who dialled, h = receiver). blob = u16 length + bytes, max 1024. Nonces 16 bytes
- SLC2: c→ `SLC2`+cNonce; h→ `SLC2`+hNonce
- SLG1: c→ `SLG1` blob(cKey, fresh); h→ `SLG1` blob(hKey, long-term) blob(commit); c→ blob(cNonce); h→ blob(hNonce); c checks commit
- SLS1: c→ `SLS1` blob(session) blob(cNonce); h→ `SLS1` blob(hNonce). Both long-term keys, known from the server's notes
- SLB1 (Bluetooth): c→ `SLB1` blob(cKey) blob(cNonce); h→ `SLB1` blob(hKey) blob(hNonce). Both long-term
- A receiver that wants the other of SLC2/SLG1 just closes. Android's sender sees EOF, so "signed in or out" shows only if a magic came back; otherwise "couldn't reach".

## Frames
u32 length (of the rest), 12-byte random nonce, AES-256-GCM ciphertext + 16-byte tag. AAD = `seidr-connect/1/<h|c>/<seq>`, the sender's side and its own
count from 0 in decimal (still `/1/` although the magic is SLC2). Plaintext = zlib stream (with header, not raw deflate) of UTF-8 JSON.
Limits: first frame, and every frame to a host from a guest/Bluetooth stranger until trusted: 256 KiB, 2 MiB unpacked; then 8 MiB, 32 MiB. Trust starts once Guest is accepted.

## Messages (`type` picks; defaults left out; unknown fields ignored). `*` = must be there
- `hello` id* name* version (6; missing = 2) verify visit
- `guest` url* username* password* session* resume theme kidOf private once open members[Member]
- `signin` url* username* password* kidOf guestAccount / `signedin` error (null = done)
- `ended` reason* (blank = say nothing)
- `op` seq* (from 1, per connection) op*
- `state` ack* version* queue index* positionMs* bufferedMs durationMs playWhenReady* playbackState* repeat* shuffle* volume maxVolume volumeSteps session members requests[{session* user* kid*}]
  - `queue` absent = unchanged; `members` absent = can't be joined, `[]` = can be, nobody has
- `synced` lists{name: comment} / `own` note / `shared` note / `knock` user* places* ask / `here` user* id* name* kind* places* (bodies: see SHR and SET)
Ops: `set` entries* index* positionMs* play shuffle repeat; `add` index* entries*; `move` from* to* newIndex*; `remove` from* to* (to exclusive);
`seek` index* positionMs* command; `play` play*; `prepare`; `stop`; `repeat` mode*; `shuffle` on*; `volume` volume* step; `release` to; `private` on*; `answer` session* letIn*; `letgo` session (absent = all).
QueueEntry: key* songId* title* artist album (always send both, even empty) albumId artistId coverArt duration(s) user ctxIndex(-1) ctxName ctxPlaylist ctxArt trackGain albumGain by. key = `<songId>|<base36 counter>`.
Member: session* user* device* kid ok(true) ack no{n,why} since.
Numbers are Media3's: playbackState 1 idle, 2 buffering, 3 ready, 4 ended; repeat 0 off, 1 one, 2 all; seek command 6 previous item, 7 previous, 8 next item, 9 next, anything else = go to index and position.
Theme: `system neutral red orange amber yellow lime green emerald teal cyan sky blue indigo violet purple magenta pink` or `hue:268.0`. Never send `system` meaning "mine".

Order: Hello both ways → Guest → State (or Ended) → Ops/States. Or Hello → SignIn → SignedIn → close. Or Hello(visit) → Synced|Own → close.
Versions: 2 unstated, 3 kids, 4 asks before sign-in, 5 receiver runs the session (minimum to play on), 6 tells own devices what it plays.

## Times
Connect 3 s per address; sender read 15 s; heartbeat 5 s; host handshake 5 s; host waits for Guest/SignIn 130 s; code compare 120 s; first State 5 s; acked request 3 s; op ack 5 s;
sign-in prompt 90 s (20 s for version < 4), sender waits 120 s; retry 1.5 s doubling to 60 s off screen, 5 tries on screen; quiet after 12 s; login check 3 s; idle end 5 min, `once` 1.5 s; Release forgets after 2 s.

## Cast
protobuf CastMessage: 1 version=0, 2 source, 3 destination, 4 namespace, 5 payload type=0, 6 payload. u32 length first, max 65536. Source `sender-seidr-<hex>`, platform `receiver-0`.
Namespaces `urn:x-cast:com.google.cast.` + `tp.connection`, `tp.heartbeat`, `receiver`, `media`. Media commands go to the app's transportId.
Used: CONNECT CLOSE PING PONG LAUNCH STOP GET_STATUS SET_VOLUME QUEUE_LOAD QUEUE_INSERT QUEUE_REMOVE QUEUE_UPDATE (repeatMode; or currentItemId+currentTime to jump) QUEUE_GET_ITEM_IDS QUEUE_GET_ITEMS PLAY PAUSE STOP SEEK.
Request timeout 5 s, LAUNCH 15 s, QUEUE_LOAD 30 s. Metadata type 3. A fresh load is reported IDLE without idleReason first: that isn't the end.

## Vectors (worked out in Python from the rules above, not yet run against Android)
account(`Luke`,`pässwörd`) = 5cb8bf36905aee74dd36159d83472bc57e3b530f9516ccf5c41767c442452991, tag 4cc7e376e257
account(`luke`,`pw`) = 9cf9d0aa47f762f1b33c8280d5a0109ed28beee4f512683c6e41f159b76e2a21, tag 140f5d486724
With cKey=91×01, hKey=91×02, cNonce=16×03, hNonce=16×04: own key (luke/pw) 0b42bca8aebe50137ca4aec00505b6d2182164f9acb8f862c73346a2da75cdf1;
commit 2d2d1861f8a52f14f6fb94cf263733502007cff2cf48d69a5b272f37ad08777f; code 422556; with shared=32×05: guest key 83d0ba5bff6d416dd2161350e6c248d16e37bb7a9c20a89a07359069c7c2370f, share key for `visit` 772e2020b94d3394a437adb976a406838bca4f3e10cabd8d21ab9709018ae3ec
Turn into shared vectors: ConnectProtocolTest (JSON strings, codes, refusals), CastTest, CastRelayTest. VolumeRulesTest isn't needed (no ARC). Still missing: a frame recorded from Android with a fixed key and nonce.

## Depends on
SHR: members, requests, moving people, share notes, one-queue decisions (`chose`, `take`, `asksAbout`). ACC: picker, put away / bring back, saving a sign-in, Kids lists. PLY: local player, queue model, fades, scrobble rule, sleep timer. SET: advanced switches, settings notes.

## Traps
- An unknown op or message type, or an explicit null in a non-null field, drops an Android peer's connection. Leave fields out; gate new ops on `hello.version`.
- Never advertise as a guest while a new login's key is still being derived.
- A client certificate isn't in Guest or SignIn: a receiver without its own can't reach a server behind one, and the login check lets it through as "unreachable".
- Read "was it playing" before letting go of the old device; tell the speaker to stop before releasing its player.
- The connecting device isn't shown as active until it has the queue, or Now Playing flashes empty.
- Don't work out queue edits from a remote queue while acks are behind.
- While receiving there's no active account, so "signed out" checks must also ask whether a guest is there.
- Quitting as a receiver sends no Ended: the sender retries, then says lost connection.
- Flatpak: network share, Avahi and hostname1 on the system bus, Inhibit and Background portals. A host firewall can block the Connect port and the relay port while mDNS still lists the PC.

## Looks wrong or differs from CLAUDE.md (read from code, not reproduced)
1. Cast, repeat one: `CastPlayer.transitioned` returns early when the key is the same, so only the first round is logged (also repeat all with one song). Local playback counts each.
2. Cast to another Seiðr: `CastPlayer.handoff` leaves `shuffle` out, so the receiver keeps its own old flag and reports it back; the shuffle button can be wrong.
3. A receiver with "Let anyone play here" off that had been signed in advertises neither `a` nor `g` while it plays for someone, so its owner's other devices can't see it until the session ends.
4. CLAUDE.md says a `once` session ends at once: it's 1.5 s. It says `u=1` is while someone's using it: it's whenever someone's signed in and the picker is down.
5. `CastPlayer`'s header comment says the speaker fetches from the server; it fetches from `CastRelay` (as CLAUDE.md says).
6. A receiver refusing the wrong handshake (`accept` throws before writing) sends nothing, so `connect_peer_changed` and the silent "it's over" on resume can't happen between Androids: the sender gets EOF, says "couldn't reach" and retries 5 times.
