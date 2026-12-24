# ACC: accounts, kids, locks, certificates, settings sync

## Wire formats (must match exactly)

**Settings sync.** Playlists `Seidr: Profile` (public) and `Seidr: Settings` (private), comment only.
One JSON object per line, current first, then up to `KEEP` = 2 earlier versions:

    {"v":1,"at":1765000000000,"set":{"theme":{"v":"red","t":1765000000000},"sort.p1":{"v":null,"t":1765000000001}}}

- `v` version (1; above 1 is never written over), `at` ms (for an earlier version, when it was put
  aside), `set` name to `{v, t}`. `v: null` is a tombstone. Android writes defaults out and ignores unknown keys.
- `APART_MS` = 3,600,000 between versions kept; `played` never goes in an earlier one. `INHERITED` t = 1.
- `played` keeps 40. Debounce: 1.5 s to the server, 0.3 s to own devices.
- After a write: `setRating(id, 0)`, or other devices aren't told.
- Connect message `Synced(lists: title -> comment)`, the current version only, sent by a device that says `visit` in its Hello.

| Name | List | Value | Default | Merge |
| --- | --- | --- | --- | --- |
| `picture` | Profile | bool | see ACC-152 | newest |
| `theme` | Profile | text | system | newest |
| `library_grid`, `others_private_playlists`, `lyrics_lookup`, `advanced_settings` | Settings | bool | false | newest |
| `share_listening`, `hide_kids_playlists`, `hide_bad_playlists` | Settings | bool | true | newest |
| `playlists_sort` / `album_sort` / `artist_sort` | Settings | text | recent / name / name | newest |
| `playlist_sort_default` | Settings | `key:asc` or `key:desc` | artist:asc | newest |
| `sort.<playlist id>` | Settings | as above | absent | newest, each |
| `star.<loved, anthems, hot, rediscover>` | Settings | ISO 8601 or null | absent | newest, each |
| `wrapped.<year>` | Settings | true | absent | only added |
| `played` | Settings | id or key to ms | absent | later time, each |

**Kids' lists**: `Seidr: Kids Approved`, `Seidr: Kids Safe Titles`, `Seidr: Kids Safe Art`, never translated.
CLAUDE.md shortens the last two; these are the real names.
**Kid logins over Connect**: `kidOf` and the guest flag in `SignIn` and `Guest`; hosts of version 3 or later only.
**Account id**: `pool|lowercase username`; key is its md5 in hex. Ids are local, but the key names files.
**Navidrome**: profile picture is a multipart POST to `/api/playlist/<id>/image`, field `image`. Users: POST
`/api/user`; PUT must send the whole record back.
**Certificate link**: `seidr-cert://client-cert?p12=<base64url, unpadded>&password=<password>`, 1 MiB at most.
**Initial colours** for other people: Java `String.hashCode` of the lowercased name, floorMod 8. UTF-16 units, wrapping i32.

## State, and what other areas need from here

- Anything per user needs a line in leave or arrive (ACC-008, ACC-009): queue, Connect, shared queues, live
  events, Listening now, library, reports, lyrics offsets, pictures, smart playlists, theme, bad reports.
- Sync: `signed_out(id)` must be false while logins are unread (ACC-073), or downloads are deleted. This matters
  far more on Linux, where a locked keyring at login is ordinary.
- Playback: one `playing rules` value (a kid's lists, or clean mode's, or none) is read by the source, the queue
  and the Cast relay. The sender checks songs; a Connect receiver never filters.
- Everything that leaves the app (MPRIS art and titles, notifications, search provider) goes through the kid rules.
- MPRIS and a locked account: Android's widget won't start a locked person's saved queue (`mayPress`), while what
  is already playing can always be controlled. Do the same for MPRIS Play and notification buttons.
- Overlaps with other areas: signed-out screen and Sign in a device (Connect), Settings layout, lists of
  playlists, Listening now, shared queues. Rows here say only what accounts and kids change about them.

## Traps

- The last known copy of synced settings and the settings themselves must be stored and cleared together.
  If only the settings are lost, their absence is read as "taken back" and is sent to every device.
- The kid rules must be worked out from the login in use at that moment, never from a signal that arrives later.
- A kid login with no rules yet is "nothing approved", never "no rules".
- Fetch the kids' lists only when `changed` or songCount moved, and keep the same object, or every screen refilters.
- A list's size is checked against its own songCount, not the listing's.
- Several same-named approved lists are joined. The first isn't enough.
- `Seidr: Profile` with no readable comment means there is a picture; a profile list made for a failed upload
  must be deleted for that reason.
- Changing the certificate needs a new TLS context: a resumed session skips the certificate.
- Take logins from the store once per start off the main loop, and wait for the keyring rather than show Log in.
- A switch mustn't cancel work in flight; it belongs to the login that began it.

## Tests to turn into shared vectors

KidRulesTest, KidGateTest, ProfilesTest (with LockRulesTest), SyncedRulesTest, the kid mode cases in
SyncEngineTest, PlainHttpTest, HiddenQueueTest. Android has no test for: list fetching in `Kids`, the
order of a switch, opening rules, setting aside unread logins (only the merge), certificate parsing. Write them here.

## Android bugs and disagreements (from reading, not run)

1. Per-user settings, stars, Wrapped! seen, recent plays and clean mode are keyed by username without the server.
   The same name on two servers shares them, and settings sync sends one server's playlist ids to the other.
2. Forgot your code: with the server unreachable and the password changed, it says the password is wrong and
   counts a try. (ACC-056)
3. A kid or guest made with a random password can't get past a forgotten code: nobody knows the password.
   Removing and adding it again is the way out.
4. If the Seidr: Profile twin is from a newer version, `exchange` returns before it reaches Seidr: Settings.
5. The listing path takes values from a comment of a newer version; the other two paths check first.
6. Log in warns about plain http only after pinging, so the token has gone by then. (ACC-041)
7. `HTTP://host` typed in capitals becomes `http://HTTP://host`. (ACC-038)
8. If the account is made on the server but the check after it fails, the server keeps it; trying again
   then says it already exists.
9. Lock's Change and Remove don't ask the old code. It may be deliberate; ported as it is.
10. A KidRulesTest comment says playlist art never shows; pictures chosen for a playlist now do.
