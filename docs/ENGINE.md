# How the engine fits together

`crates/engine` does everything that needs a network, a disk or a clock. `crates/core` has the rules it goes by.
Neither knows GTK. `Engine` (one per process) holds one of each part below; `app`'s
`backend.rs` starts it, tells it about the network and the window, and gives it to pages (`backend::engine()`, or why it couldn't start).

## Work and the window

- The engine has its own tokio runtime. GTK's main loop never runs its futures directly: anything that touches the network, a file or
  a timer needs that runtime. `engine.spawn(future)` gives a `Task`, which can be awaited from GTK's loop (`glib::spawn_future_local`).
  **Dropping a `Task` cancels it**; `detach()` lets it finish. So a page keeps its load in a field, and a newer load replaces the older.
- State is a tokio `watch` (status, who's signed in, the listing), which can be awaited anywhere. One-off news is `Bus`:
  `engine.bus.changes()`, `edits()`, `syncs()`. A listener that falls behind is told "everything" rather than losing one.
- `engine.reloads(Page::Home)` says when a page should load again (the waits are in `core::load`).

## One client per login

- `Login` is an address, a name and a `Secret`; none of them prints. `Who` is a login and what it is here: an `Account`
  (with its `AccountId`), a `Visitor` (Connect's guest, in memory only) or `Trying` (not kept yet).
- `engine.client()` gives the `Client` of whoever's in use, `engine.client_of(&who)` anybody's. Something made of several
  requests takes one and keeps it, so switching account half-way can't finish it as someone else.

## Accounts

`engine.accounts` is the only thing that changes who's in use. `watch()` gives the list, who's in use, and the `Stage` the window is on. Its rules are
in `core::accounts`. **Whatever keeps something of a person's joins** (`accounts.join(Arc<dyn Theirs>)`, playback first): it's told to `leave`
before anybody else is in use, to `arrive`, and to `forget` when they sign out. A setting of one person's is named `db::own("theme", &who)`.

**Listed means signed in**: `accounts.who(id)` is None while the keyring's shut, which never means anything of theirs may go. `accounts.secrets()`
keeps passwords, codes (`lock:<account key>`) and keys by name, in a file only the desktop's keyring can open, or with none in a private plain one.

`accounts.set_lock`, `try_code` and `try_password` are the locks. **A forgotten code** can also come off from another device (`connect/locks.rs`,
Android's `LockCall`; the rules are `core::lock_reset`): only while the `Forgot` from `connect.forgot(&id)` is kept, for one of that person's own
devices or their grown-up's, as the server's lists say by its key. The question names the device as it names itself on the line, never as it's
advertised, and where anybody can say they're somebody (`may_take_locks_off` is `Password`) it takes the password, whose wrong tries count apart
from the lock's (`is_password`). `engine.avatars` keeps a copy of each account's picture, from its `Seidr: Profile` list, and `faces()` has
everybody's; it's brought up to date by `Theirs::refresh`, along with the name and their settings.

## Settings that follow a person

`engine.synced` keeps what someone chooses in the comments of their `Seidr: Profile` and `Seidr: Settings` lists; the format and who wins
are `core::synced`'s. **You only save the setting** with `prefs.set(Store::Portable, &db::own(…), …)`: it's compared with the copy last
seen, sent 1.5 s later, and kept till it could be. A new one that's to be synced goes in `SWITCHES` or `WORDS` there, and nothing else does.

- Write a switch as `true` or `false`, and only when it's pressed: a value that's there is a choice. Never write a default.
- One that's changed as a whole (a list in JSON) goes through `prefs.edit`, or two changes at once lose one.
- `news()`: something was changed by another device. What shows a setting follows it, or `choices`, `library` and `plays`.
- **Whoever writes in either list takes `synced.turn(id)` first** and reads the listing again after that, as the picture does.
- Two things there aren't settings: Connect's secret (Settings) and which devices are theirs, with their keys (Profile; Bluetooth's names
  are believed only with a key that's in that person's list). A device takes itself out when they sign out (`Theirs::signed_out`).
- Never over a read that failed, or a newer format's comment. The guest's are left alone. `to_say()` and `heard()` are for Connect.

## Pages use the library

`engine.library` is what the server has, through the rules of whoever's looking (`core::shelf`, `core::kids`), pictures and lyrics too.
Playlists, loves, stars, built-in lists and playlists' song ids are `watch`es: there from the last-seen copy at once, and emptied the moment
somebody else signs in. `set_loved` and `set_starred` show at once and go back if the server says no. `engine.plays`: when each playlist was last played.

**A kid's or the guest's login fails closed.** `client()` and `client_of()` refuse it (`Error::Limited`), and nothing shows until
`library.set_kid_rules` has their lists. Code inside the engine can reach the raw client, and must go by the rules itself.
`engine.kids` fetches them (whole and strict, or not at all: the last complete ones stand, and none is nothing), keeps them in
`data/kids`, and says what plays: `may_play` when a song's opened, `may_have` when one's queued or downloaded. They come when somebody
arrives, with every pass, every minute, and when one's announced as changed. `kids.refresh_of(client)` gives anybody's, fetched now.
**Clean mode** is a grown-up's own lists, by the same way, for what plays here only: `may_play` says no and `may_have` yes, so the
queue hides those songs and gives them back. Only a person turns off what a person turned on: `clean_on(true)` marks it as a kid's.

**Reports** (`engine.reports`, `core::reports`): a song's reported if the server's list, an edit that waits or one on its way says
so. While it's on, `queue.set_blocked` keeps those on Bad: Songs out, except of what another device plays here.

## Strict and lenient are different types

| | For | Gives | When the server's out of reach |
| --- | --- | --- | --- |
| `client.strict` | sync, edits, stars, plays, probes | `Fresh<T>` | an error, always |
| `client.screens` | pages | `Seen<T>` (`kept`: from the last-seen copy) | the last reply kept, if there is one |
| `client.native()` | Navidrome's own API | plain values, whole or an error | an error |

Only the strict client can make a `Fresh`. **Whatever decides a deletion or an edit takes `Fresh<T>`**, so a kept reply won't
compile. A strict listing with its wrapper missing is an error, not an empty list. A screen's reply that lands after a switch is
`Error::AccountChanged`.

## Sync

The rules are `core::sync` (read its top first). `engine.downloads` starts the passes, downloads the songs and says how it's going
(`shown()`, `syncing()`). `passes.rs` is what a pass does, in order; `run.rs` and `fetch.rs` the downloader; `folders.rs` where
files are; `companions.rs` covers and lyrics beside them.

- Want a pass? `bus.sync(…)`, never a call of your own. One for sources that aren't switched on is ignored. All that's asked
  meanwhile is one pass. By itself: every 45 minutes for everybody signed in, and a minute after one that failed.
- One `tokio::sync::Mutex<Files<…>>` for the process. Every pass, sweep, Download switched off, account taken off and the
  downloader's commit holds it: `Files` is what deletes, so there's no pass without it.
- One `SyncEngine` per account, kept between passes (it remembers which kids' list it has dealt with): an
  `AccountServer` (strict only, as that account), a `sync_store::Account`, and an `Around` (what's playing, the time).
- To send something before a pass looks at the server, or do something after one: `Hook::before_sync` and `after_sync`. They get
  the client of whoever the pass is for, who may not be in use.
- **A pass that would delete more than half of someone's downloads (50 at least, over a day) holds them and asks** (`core::sync::ask`,
  `downloads.answer`). What's taken out of a list *here* is noted
  (`editor/taken.rs`, `library/stars.rs`), or it's asked about too. **A note names only songs that source no longer has because of that
  edit, and whatever puts one back takes it away**; when that can't be known there's none. A new kind of write goes between
  `Takes::begin` and `Taking::done`. **An edit never waits for it**: what folders lost is worked out after the write, and the pass waits (`before_judging`).
  Only new rules wait (3 s at most) till none of our requests for that playlist's songs is under way, or Navidrome may keep the old ones' (`Takes::before_rules`).
- The music folder has a marker file with this Seiðr's own id. Without it the disk isn't there, and nothing's downloaded or believed gone.
- `Lists` gives it the built-in playlists (`stock_source.rs`, by `core::stock`) and the kids' list, as `Fresh`. `client.native()`
  gives plain values: `Fresh::from_whole` is only for what's been checked to be all of it.
- Changed the rules? `scripts/sync-mutants.py` breaks them on purpose and checks the made-up histories notice.

## Editing playlists

`engine.editor` is the only thing that changes a playlist's songs or name, always as the account that asked, going by the server's list
as it is now. The rules are `core::sync::edits`. The page's own list is never the truth: afterwards it's fetched again.

- Out of reach: adding, removing and renaming wait in `pending_edit` (`Outcome::Queued`) and go first in the next pass, in order.
  Everything else needs the server, and says so. A refusal is dropped; a login to put right keeps them.
- **A write that may have landed** (`Error::maybe_done`) is marked `tried`, with how the playlist looked before, so the next go
  can see whether it did rather than do it twice.
- Reordering and undoing a removal are the only ones that send a whole list, and only over the exact list that was seen.
- **Rules** (`editor/smart.rs`) are saved only over the rules that were seen, never queued; a page is given theirs on a conflict.
- **Folders** (`editor/folders.rs`, rules in `core::folders`) are smart playlists with a comment of ours. `library.folders()` is the
  tree, with the names the server has; `library.playlists()` has short ones, so write names through the editor only. `is_plain`: never
  plays, from anywhere.
- **History** (`engine.history`) keeps each earlier version of the user's own playlists, and those deleted, on this device.
- Its picture: `library.set_picture`. Which have one, and whether the server takes them: `library.pictures()`.

## The queue

`engine.queue` is whoever's in use's queue, and what buttons, media keys and pages call. `start`, `add` and the edits show at once
(`watch()`), tell the player and are kept in `queues/`, one an account. The list and its rules are `core::queue`, with nothing else in it.

- The player says which song it's at, and the queue follows. After a click it's told where to go, and older news is ignored until
  it's there.
- Songs kept out (reported, not approved) leave the list and come back to their place: `set_blocked`, and `rules_changed` whenever a
  kids' or clean mode list changes. `core::queue::hidden::edits` gives the ranges for a list on screen or another device.
- For what counts plays: `spot().played` is seconds really heard, and `News::Started` comes once for each playing.
- For sync: `current_song()`'s file must stay. When `watch()` shows another, sweep.
- `go_away(player, theirs, sent)` puts another player (`remote::Remote`, Cast) in this computer's place; its own queue waits, and is the
  one that's kept. `mirror` takes in what that player says, `come_back` ends it, `handed()` is the queue where it's got to.

## Playing

`engine.sound` plays on this computer, behind the `Player` trait (Connect and Cast put a remote one in its place). It's given a `Line`
(the queue as keys and song ids) and never changes it; whoever has the queue does. `Now` is what to show, `News` what happened,
`spot()` where it is to the sample.

- One thread (`mixer.rs`) owns everything and does all the mixing: fades, levelling, joins. A `Deck` decodes one song ahead with
  GStreamer and trims its padding; an `Output` is one long stream to the system. Every setting a person hears is applied to samples, so
  the system's volume is only ever the user's.
- A song comes from `Songs::file` (downloads), else the server. `Songs::allowed` is asked before any file or request: kids' rules and
  clean mode go there, whatever's in the queue.
- Something new shows at once and is heard after a fade. `How::Fade` is a person's, `How::Now` the engine's own.
- Surround sound is mixed down to stereo.
- MP3s made by the server have about 11 ms of padding left at the end: the length isn't known, so it can't be cut.
- Tested to the sample in `crates/engine/tests/sound`, on an output with no clock. That can't show being late: try changes to
  timing with `examples/play.rs` against the throwaway server too. An hour of joins: `cargo test --release -- --ignored an_hour`.
- Don't ask GStreamer 1.28 how long an appsink's queue is, or limit it by time: both go wrong, and the second waits for ever.

## The visualiser

`engine.vis` has what's chosen (per person), what the tuner's learned (per computer) and `pack`, the presets: downloaded, never shipped,
and every file checked against `data/milkdrop/manifest.txt`. `crates/visualiser` draws on a thread and GL context of its own, as projectM
only draws to framebuffer 0, and hands over textures. GTK's frame clock paces it.

- **It must be let go of to stop.** The app keeps its `View` until the page leaves the window; a hidden one goes on drawing.
- The mixer copies what it plays only while `sound.tap(true)`, and never waits: a block nobody's taken is dropped. `Ears` finds the part
  that's being heard now.
- What's learned about speed is forgotten when the graphics card or its driver changes.

## Wrapped!

`wrapped.rs` makes it in December (and January, if it's missing), once per person. Nothing locks a server, so each device looks
again just before writing, and takes its own away if there turn out to be two. One another tool made always wins. Its numbers are `core::wrapped`'s, the same as
Android's to the bit (`vectors/wrapped`). The covers it uploads come from `Setup.draw_wrapped`, drawn by the app.

- `engine.story` plays the top songs for a story, beside the queue: that one waits and goes on afterwards. Close it with the story.
- What's been watched is `engine.synced.watched()`, on every device.

## Plays, the sleep timer and controls from outside

- `engine.scrobbles` counts what this computer plays, and writes each play down before sending it, so none is lost by quitting, being
  offline or changing account. Whoever's play it is, it's sent as them: `catch_up(client)` for a sync, and by itself at every sync, sign-in
  and 15 minutes. A shared queue follows `counted()` and logs with `log(client, song, at)`. Private listening is `share_listening`.
- `engine.sleep`: `stop_in(minutes)`, `stop_at_end_of_song()`, `cancel()`. `watch()` is None again once the last fade begins.
- `library.by_name(words, …)` finds what "play X" means. `Engine::play` starts it, and says no while a visitor's playing.
- The app's `outside/` has MPRIS, the icon in the menu bar (`tray.rs`), `--play`, the desktop's search, and staying on with the window closed. Each asks
  `core::outside::song` at every press, so nothing gets past a lock. Another app never gets an address on the server.

## Lyrics

`engine.library` has the server's. Only when it has none: `engine.online_lyrics` (lrclib.net, asked first unless
`choices.look_up_lyrics`; tests give `Setup.lyrics_site`, never the real one). `engine.offsets` keeps the timing nudges as bookmarks
the phones read: `set` sends at once, and **a sync pass calls `offsets.sync()` before the engine** (SYN-068), which nothing does yet.

## Connect

`engine.connect` is Seiðr on other devices (Android's protocol 7; the pure half is `core::connect`). **Who gets in is one value,
`Posture`**, worked out again whenever who's in use changes: the account's key, whether the picker's up, whether anyone may play
here. Adverts, the device list and every line go by it. While it isn't known whose this computer is, nothing's advertised and callers wait.

- **An own device proves the password and the account's secret** (`SLC3`, `core::connect::keys`): 32 random bytes in their private
  `Seidr: Settings` list, so guessing the password from what's on the network can't be checked against anything. `engine.synced` makes and watches it.
  **Not known yet is never "there's none"**: only the server's own answer says that (one that only says something went wrong, once it's been so
  for ten minutes), and until then nobody's dialled or let in as one's own.
- `near.rs`: mDNS with `mdns-sd`, only if `Setup::nearby` (the app). **A test never sets it**: `connect.meet(&other)` does the same by hand.
  Names go out in lower case, or `mdns-sd` doesn't answer for them (`advert`).
- `back.rs`: **past a firewall.** One that's found and can't be called is asked to call back, by a second mDNS service that's up for a moment
  (`CALL_BACK_SERVICE`). Every call out goes through `reach`, which does that; who's calling and who answers stay the same. Both ends use the ports of
  the call that failed, so a firewall at either takes the call back for an answer, which is why the listener's port is shared (`listen_at`).
  Android's `CallBack.kt` asks too, and only this app answers (`b=1` in its advert). A firewall that stops mDNS as well, or both ends refusing with a
  reset, still can't be passed. Nor can it help a Cast device, which chooses the port it calls from.
- `host.rs`: playing for another device. Its login is `InUse::visitor`; whoever was here is put away (`Accounts::make_way`). Not when it's
  from another device of the account in use: then there's no visitor, it's the account's own queue, and the session is only who controls it
  (`begin_own`, `Connect::was_sent`).
  Ops are carried out on `engine.queue` (`queue/remote.rs`) in order, under one lock, and always acknowledged. No kids' or Bad: rules: the sender has asked.
- `dial` greets a device and has somebody compare a code where that's due; `sign_in` and `tell_mine` are made of it.
- **A device is known by its key** (`known_key`), as its id is in its advert for anyone to copy. One never met is trusted when somebody
  picks it, as on Android, and known from then; a changed key has the code compared. **Nothing that happens by itself goes to a key that
  isn't the known one**, or to one never met. An own device says its key in its hello, on the line that shows it's one (`Hello.key`), and each
  device writes its own into the public `Seidr: Profile` list. `known_keys` is what was met and one's own list, never anybody else's: anyone
  can write any name into theirs. `is_new` is a device open to anyone that's in neither.
- **A session is one person's**: its id counts only with the key of the device it began with. Only that device can say it's over: a refusal
  is sealed with the host's key (`With::Refused`), and an unsealed one is a line that's down.
- **Whoever calls waits at the door** (`door.rs`) until they're let in: 24 at once, 8 from one address, 15 seconds each, and longer only while
  somebody compares a code or answers a question. A session has 4 lines at most. An address that isn't one (`is_address`) is hung up on before
  anybody makes way for it, and whatever numbers or keys a device sends must do no harm (`queue/remote.rs`, `sound/deck.rs`).
- Coming back to a session (`resume`) says which one, never the login: Android, tvOS and `host.rs` don't read it there.
- It joins `Theirs` first, so a sender hears why before the queue's emptied. What people read comes from the app (`Setup::words`, `Say`).
- `away.rs` is the sending side: `play_on(Some(peer))`, `play_on(None)` for here, `plays_on()` for the button and the sign. One `Link` at a
  time, dialled again by itself. `checked` is where kids' rules, Bad: Songs and clean mode leave songs out of what's sent.
- `remote.rs` is any device that's driven by ops: it shows each at once, and goes back to what the device last said if that's not
  acknowledged in time. **Whoever plays counts the plays**, so nothing here does while it's elsewhere.
- A Cast device is in the same list (`Peer::cast`) and goes through the same `play_on`: `speaker.rs`, and Google Cast below.
- Kept: its id, whether anyone may play, the port and others' fingerprints in `Device`; the account's key and its own long-term one as secrets.

## Google Cast

A speaker can't look after a queue, so to `engine.queue` it's a `Player` like this computer's sound, not a device driven by ops: `sent_on()`
is false and `casts_to()` has it. **This computer still answers for the queue, counts the plays and tells Listening now.**

- `cast/link.rs` is the line (TLS, its certificate unchecked, as nowhere else), `cast/mod.rs` the player: the song that's on and the next
  two are there, by queue key. What it reports within 2.5 s of a command, or while a seek is unanswered, doesn't undo it.
  Nor does what it still says of a load that another has overtaken (`asked`, `replaces`). It moves at once and the queue hears a moment
  later, so take the queue from it with `handed_now`.
- **A Cast device that can't get in says nothing, ever** (seen on a real one): one that hasn't come for its first song in 8 s is given up on
  (`Said::Blocked`), and its receiver stopped, or it wouldn't come the next time either. `connect.blocked()` has the app show its guide.
- `firewall.rs`: the ports are always the same (`core::firewall`: 17317 for devices, 17318 and 17319 for casting), so one set of steps opens
  everything. firewalld is asked on D-Bus and can be changed there; any other is a guess from `os-release`, and people do it themselves.
  `examples/firewall.rs` tries it on a real firewalld in a container (with `allow`, it changes it).
- `cast/relay.rs` gives it songs and covers, over plain HTTP on the address it was reached from. A new secret path for each session, only
  what's in the queue, and `queue.keeps_out` asked at every request. The server's address and the login never leave.
- `cast/pretend.rs` is a receiver for tests (`connect.meet_speaker`); `examples/cast_receiver.rs` is the same for a driver's session, and
  refuses to run anywhere else. **Never look for `_googlecast._tcp` on the real network from a test.**
- A real one: `SEIDR_TEST_CAST=host cargo test -p seidr-engine a_real_one -- --ignored --nocapture` only asks how it is. With
  `SEIDR_TEST_CAST_URL` it plays that, at `SEIDR_TEST_CAST_VOLUME` (0.1).

## One queue for each person

`engine.own` (Android's OwnSession; the rules are `core::share::own`). Each device says what it has in a playlist of its own, `Seidr: Queue`
(`ShareBox`), and works out alone from everybody's who has the queue. The others show and drive it while their window can be seen,
through a `Remote`, or copy it once it can't be reached. `asks_about()` before anything new plays (the app's `connect/where_to.rs`).

- Not for the guest account, nor a visit that's `open`. A device playing for somebody answers for them.
- Locks, in this order: `own`'s, the queue's, the remote's, what's asked of it. Nothing's awaited under any.
- `leave` and quitting say the last word, and nothing is written after it, or the next device would wait for one that's gone.
- A test that counts playlists or writes turns it off: `own.set_on(false)`.

## Sharing a queue

`engine.sharing` (Android's ShareSession; the rules and note formats are `core::share`): somebody else in this queue, or this device in
theirs. Asking, being let in and leaving are notes in public `Seidr: Queue` playlists, each written only by its owner; ops go over a direct
line when there is one (`share` lines, `core::share`), and by the server otherwise.

- **A direct line counts only after the guest's first message**, which has to come within 10 s: the handshake alone doesn't prove whose key it is.
- The queue is the host's: a guest drives it with a `Remote`, so nothing sounds here and `Player::is_here` is false. What the guest had is
  put away before and comes back after, whichever way it ends.
- **The host decides what a kid gets**: a kid's note says so, songs they may not hear reach them without title or picture, and they can only
  add (`KidRules::queued`) and take their own back. Clean mode is on while one's there. The kid's own device refuses the rest as well.
- The members go along when the host plays on another device (`move_to`, `adopt`); a device being driven never answers for them.
  A Cast device can't answer, so they stay with this computer, or come to it from wherever they were (`speaker.rs`).
- Locks, in this order: `host.now`, `own`'s, `sharing`'s, the queue's, the remote's, what's asked of it. Never send on a `watch` in a statement that borrows it.
- **Over Bluetooth** (`near.rs`, on `engine::bluetooth`): a host advertises a tag, a looker calls it once to learn whose it is, and a line
  stays open for whoever's asking. `bluetooth` is BlueZ over D-Bus, and `l2cap.rs` the sockets, which BlueZ has no API for. `Setup.bluetooth`
  None, no adapter, or a sandbox without the permission are all `Radio::None`: nothing's offered. Before `let_near(true)`, and after false, `Bluetooth` neither advertises, looks nor calls (`allow`).
  Looking is started again every 4 s, as an adapter tells of each advert once.
- `asks.rs` is who's asking, for the app: `requests()`, then `answer(session, bool)`. `near()` is who has the app open on this network.

## Errors

One `Error` (in core), used by what to do: `out_of_reach()` (no connection, a time limit, a proxy's 502-504, a web page, a reply cut
short), `not_found()` (code 70), `refused_for_good()` (the server's own no, not about the login: the only reason to drop a waiting
play or edit), `login_refused()`, `gone()`, and `maybe_done()` (a write may have happened although it failed: compare before
doing it again). `Display` is English, for the log; screens word errors through `tr!`.

## Is the server there?

`Status` is the network, as the app reports it (`engine.set_network`), and whether the last request got through. Any request by the login in use counts; a
cancelled one, or another account's, doesn't. `Reach` pings at sign-in, 1.5 s after the last network change, every 30 s while
out of reach, and on waking. `returns` goes up each time it comes back; that asks for a sync, and is when covers try again.
A server on this computer is there whatever the network says. The player reports a dead stream with `status.failed()`.

## Live events

`Live` listens while `engine.look(true)` (the window's being looked at) or while anything holds a `Keeper`. It turns each event into
`core::events::News`. What acts on them is a `Hook`, added with `engine.bus.hook(…)`: the library, kids, Listening now, sharing and one
queue each fill in the methods they care about. While the window's seen, `Listing` is also fetched every minute, and says what
changed. `listed` and `seen` say only what the server itself said. `listed` comes for a visitor too, as their queue goes by it;
playlist history leaves theirs out.

## Listening now

`engine.listening` tells the others on the server what this device plays (the person's `Seidr: Listening` list, then the server's own
now playing), and says who else is listening: `others()`, only while something on screen holds `look()` and the window's seen.
Songs in it are already as a kid may see them. `private()` is none for
whoever has no say. Going private is owed until the server's been told, also over a restart. Closing says "stopped" and waits up to 2 s for it, also on SIGTERM (`told_to_stop`).

## Files

`Dirs` is given by the app (the XDG folders plus the app id), so tests use a temporary one.

| Where | What |
| --- | --- |
| data `/seidr.db` | SQLite through `Db`: numbered migrations, one writer. A newer version's file is refused, never wiped |
| data `/secrets.keyring`, `/secrets.json` | `Secrets`: encrypted, or plain where there's no keyring |
| data `/responses/<account key>/` | Last-seen replies, one file each, written beside and renamed |
| cache `/visitors/` | The same for a visitor or a login being tried. Emptied at start, and when they go |
| cache `/covers/` | 512 MB of pictures by server, id and size, never by address (`engine.covers`). Ones beside downloads come first |
| data `/music/`, `/covers/<pool>/` | Downloads: `<id>.<suffix>`, `<id>.part`; other servers' in `music/<pool>/`. Or `Seidr` in a folder somebody chose |
| cache `/outside/` | Covers as files for other programs: 200 and 50 MB at most (`engine.cover_files`) |

`engine.prefs` is a small table in the database: `Portable` (would suit another computer) and `Device` (wouldn't). Secrets go in neither.
Copied to another computer, `Device` and the accounts are dropped at the first start there.

## The log

`log::warn!` and `info!` go to a file of our own (`logbook`), for Share a log, and so do the toolkit's warnings and a crash. Passwords and tokens
are taken out on the way in, the rest when it's shown (`core::log_export`). Whoever learns other names (devices, visitors) gives them to
`shared_log`'s `known`.

## Clocks

Tokio's timers and `Instant` stop while the computer sleeps. `clock::boottime()` and `clock::until(deadline)` don't; use them for any limit
a person would count in real time (a lock, a sleep timer, a lost device). `engine.wakes()` changes on waking, when
connections are replaced and everything looks again. Tests shorten waits through `Pace`.

## The network

`Http` has a client for the user's server and a public one (lrclib.net) that never shows a certificate. `engine.client_cert` puts a client
certificate there with `Http::set_tls`, which also drops every open connection; requests wait while it's read from the keyring. Neither follows https to http, and neither sends a `Referer`. Media
isn't asked for compressed.

**Never log** an address with a login (`Signed`), a token or a header. `reqwest::Error` and `Response` print addresses: they stay inside
`http.rs`. Only targets starting `seidr` may be written to a log file; other crates' lines can hold addresses.

## Tests

`testing::Server` answers however a test likes (behind the `testing` feature for other crates). `tests/navidrome.rs` runs against the throwaway
Navidrome when `SEIDR_TEST_ND` names its folder; `scripts/test-server.sh` starts one, runs it and stops it.
