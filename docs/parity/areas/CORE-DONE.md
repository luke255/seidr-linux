# What devices share: which rules are ready in core

`crates/core/src/{connect,share,cast,listening,synced}` hold the protocol and rules, pure: time, randomness and keys are
passed in. None of these rows is built until the job that owns it calls the function and does the rest, so none is marked.
Rows not listed have nothing of theirs in core. `Playlist` and `NowPlaying` are `server::model`'s, straight from a listing.

Every function named here must be called by the end of C5 and D1 (`rg -w <name> crates/{engine,seidr}`).

## C1 (Connect: this device as host, finding, signing in)

| Row | Ready | Still to do |
| --- | --- | --- |
| CON-002, 006, 097 | `discovery::{SERVICE, instance, Advert, txt}`: name cut to 60, `a`, `g`, `u` | Advertise it; nothing while the key's being derived |
| CON-003 | `message::{PHONE, TV, HEADSET, SPEAKER, SPEAKER_GROUP, COMPUTER}` | Icons; anything else is a phone |
| CON-011, 012 | `Found::device(own_id, tag)`; `discovery::listed` sorts and drops doubles | Keep every `Found`, and judge them again when the account changes |
| CON-013, 155 | `Peer::hosts` has `h`, IPv4, IPv6 in that order | Dial them in turn |
| CON-014 | `Found::nearby(own_id)` | Remember them for `share` |
| CON-015, 016, 017 | `AccountKey::{derive, from_bytes, as_bytes, tag}`, `keys::login_id` (what the kept key is for) | Derive off the main thread (it's slow on purpose), keep it encrypted, make dials and calls wait |
| CON-018 | `Identity::{new, from_pkcs8, to_pkcs8, public}` | Make one (32 random bytes; None: try others) and keep it encrypted |
| CON-019, 020 | `Line { send: Sealer, receive: Opener }`; limits, order and replays inside; `Opener::trust` | A fresh random nonce for each `seal`; `next` until None after each `feed`; `trust` once a Guest is accepted or someone let in; any error ends the line |
| CON-021, 022, 023, 163, 164 | `Handshake::{dial_account, dial_guest, answer}`, `Takes::network(account, guests, …)` | Sockets. On `SignedInOrOut` close without a word. Come back with `dial_guest` |
| CON-024 | `Handshake::meet`, `Takes::near`, `With::Met` | D4: the socket |
| CON-025 | `Handshake::dial_share`, `Takes::network`'s `key_of`, `With::Share` | C5: say whose key each session has (`share::notes::key_bytes`) |
| CON-026, 027, 113, 115 | `Hello`, `PROTOCOL`, `UNSTATED`, `KIDS`, `SESSION`, `OWN`, `SIGN_IN_PROMPT`; the JSON's leniency is `connect::json`'s | Look at `Hello::version` before sending what's newer |
| CON-028 | `Hello::visit`, `Message::{Synced, Own}` | One message, then close |
| CON-066, 067, 106 | `With::Guest { host_key, code }`, `keys::fingerprint` | Remember the fingerprint by device id; both dialogs; `Hello::verify` |
| CON-068 | `LineError::{WrongAccount, SignedInOrOut, NotSeidr, …}` | The wording |
| CON-069, 074, 075, 076, 077, 084, 091, 161 | `Message::{Guest, Op, State, Ended}`, `RemoteOp`, `SEEK_*`, `State::ack` | Carry them out: indexes and modes are as sent, so check them. Android's `once` ends 1.5 s after the queue |
| CON-078, 079 | `VolumeRules::{shown, ask, did_set, learned}`, `StepPacer::{press, take, level}` | Say which `Link` an output is; keep `learned`; a timer for `press`'s wait |
| CON-114, 117, 118 | `Message::{SignIn, SignedIn}` | Ask, ping, sign in; tidy the address (`address`) |

## C2 (Play on another device)

| Row | Ready | Still to do |
| --- | --- | --- |
| CON-038 | `discovery::listed` (given this device's own addresses) | The dialog, in the language's own order (`by_name`) |
| CON-039, 040, 043, 044, 045, 046, 060, 063, 064, 065, 162, 165 | `Guest`, `State`, `RemoteOp::{SetQueue, Release, Private, Answer, LetGo}`, `OWN` | The remote player. Leave songs out before sending: the receiver won't |
| CON-048, 049, 050, 051, 058 | `RemoteOp`, `State`, `QueueEntry` | Holding ops till the line's back, showing them at once, doubled keys |
| CON-052, 053 | `RemoteOp::Volume { step }`, `State::volume_steps` | The keys and slider |
| CON-056, 059 | `Guest::resume`, `Peer` (kept as JSON with `json::to_string`) | Trying again; what's remembered |

## D1 (Cast)

| Row | Ready | Still to do |
| --- | --- | --- |
| CON-120, 121 | `discovery::{CAST_SERVICE, CAST_PORT, cast_peer}`, `Found::cast` | Browse |
| CON-122, 123, 124 | `cast::wire::{CastMessage, Deframer}`, `protocol::{plain, launch, get_status, receiver_status}` | TLS, timers, matching `requestId` |
| CON-126, 131, 133 | `protocol::{receiver_status, media_status, item_ids, item_keys}`; an `Err` is a reply to drop, not a dead line | What each means for the queue |
| CON-127, 129 | `protocol::{queue_load, Item}` | |
| CON-128, 130, 132, 136 | `queue::{upcoming, plan}`, `protocol::{queue_insert, queue_remove, queue_jump, queue_repeat, queue_item_ids, queue_items}`; `plan` None: load it afresh | Pace of 0.3 s. With nothing current don't call `upcoming` |
| CON-125, 135, 138 | `protocol::{media_command, seek, stop}` | Timers |
| CON-137 | `protocol::set_volume` (kept in 0 to 1), `ReceiverStatus::{volume, step, muted}` | Its own steps |
| CON-144, 146, 151, 152 | `relay::{token, song_path, art_path, read_head, route, parse_range}` | The server; 405 for other methods; 416 and 404 |
| CON-149 | `relay::audio_type` | Files first, then the rest passed on |

## C3 (Listening now)

| Row | Ready | Still to do |
| --- | --- | --- |
| SHR-001 | `listening::is_status_list`, `synced::List::of`, `share::rules::is_share_list`; all of them: `names::is_hidden` | Hide them |
| SHR-007, 008 | `StatusList::{from_comment, to_comment}`, `DeviceStatus`, `Output` | `join` is 1 |
| SHR-010 | `listening::until` | |
| SHR-014, 025 | `StatusList::with_device` (None takes it out; no devices left: delete the list) | Fetch strictly, write, ring |
| SHR-021 | `listening::{HEADPHONES, BLUETOOTH, CAR}` and `connect::message`'s kinds | Which output it is |
| SHR-028, 029, 030, 031 | `listening::listeners(me, lists, server, now, here)`; `Listener::{is_app, reported}` (`reported`: its place in `server`) | Poll and fetch |
| SHR-022 | `Listener::joinable` | |
| SHR-037, 038, 046 | `listening::cards`, `Card::people` | The section |
| SHR-051 | `Listener::position_at` | |

## C4 (one queue on all your devices)

| Row | Ready | Still to do |
| --- | --- | --- |
| SHR-162, 163, 190 | `OwnNote::{to_comment, from_comment}`, `Hold`, `OwnAsk`; `own::{notes, BEFORE, AFTER}` with `rules::window` | When there's one; ready for buffering and idle |
| SHR-164, 166, 167, 187 | `own::{decide, best}` (`Mine`, `Where`, `Verdict`) | Do what it says. `Where::Car` never happens here (SHR-183) |
| SHR-168 | `Where::{Screen, Away}`, `own::WATCHED_MS` | What counts as looking |
| SHR-169, 170 | `own::until`, `Hold::{live, playing, position_at}` | |
| SHR-171 | `rules::by_key(op, queue, current, own::MAX_SET)`, `NumberedOp`, `Hold::acks` | |
| SHR-176 | `Message::Own` | |
| SHR-181 | `message::OWN`, `Hold::through` | |
| SHR-182 | `own::took`, `Hold::members` | |

## C5 (shared queues) and D4 (Bluetooth)

| Row | Ready | Still to do |
| --- | --- | --- |
| SHR-080, 101, 102 | `ShareNote::{ask, room, to_comment, from_comment}`, `Ask`, `Room`, `Member`, `rules::posts` | |
| SHR-092, 094, 095, 136 | `rules::{rooms, QUIET_MS, MEMBER_QUIET_MS}` (a moved or quiet room isn't there) | |
| SHR-082 | `Room::people` | |
| SHR-103, 114 | `rules::{window, BEFORE, AFTER, MAX_SET}` | |
| SHR-113, 114, 115, 116, 117, 118 | `rules::{by_key, place_after}`, `ShareOp` | Carry out, once each, by `n`. `RemoteOp::Stop` and `Prepare` mean nothing there |
| SHR-122, 130 | `Refusal`, `NO_SIGNAL`, `NO_APPROVAL` | |
| SHR-123, 124, 125 | `rules::{owed, PLAYS}`, `Played::id` | Log them, remember the ids |
| SHR-128, 129 | `rules::{kid_may_add, kid_place, KID_WAITING}` | The host asks too. Android drops an add over the limit with no reason |
| SHR-139, 140 | `Handshake::dial_share`, `notes::{key_text, key_bytes}`, `Message::Shared` | |
| SHR-142, 143, 146, 153 | `near::{SERVICE, tag, advert, read_advert, filter}`; `advert` takes a one-byte socket number | BlueZ |
| SHR-147, 148, 149 | `near::{places, same_server}` with `With::Met`'s salt, `Message::{Knock, Here}` | Say no name until `same_server` |

## B7 (settings that follow a person)

| Row | Ready | Still to do |
| --- | --- | --- |
| ACC-137, 138, 143, 144 | `synced::{List, Comment}`: `parse`, `too_new` (write nothing then), `write`, `next` | Fetch strictly, write, ring |
| ACC-139, 148 | `synced::merge` (the server's first) | |
| ACC-140, 141, 142 | `synced::note` (`ours`, `first_time`), `synced::changes` | `ours` and the names themselves (`vectors/notes/settings-names.json`) |
| ACC-146 | `Message::Synced` | |
| ACC-152 | `synced::{PICTURE, has_picture, read}` | |
| ACC-167 | `synced::{PLAYED, plays, plays_value}` | |

## Proof

`cargo test -p seidr-core`: each module's `tests.rs` has Android's tests by the same names and its vectors;
`connect/fuzz.rs` feeds every reader what's gone wrong (how to run it for longer is at its top).
`scripts/checks/shared-rules.sh` sees that no Android test is missing and that nothing here can panic on what it reads.

Vectors these modules don't answer for: `notes/settings-names.json` (B7), `notes/lyrics-offset.json`, and the `kids`
column of `notes/hidden-lists.json` (`KidRules`).
