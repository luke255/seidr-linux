# SET notes: settings, start, permissions, updates, logs, translations

## Every setting at a glance

Stores: S = `settings` (portable), D = `device` (this device only), V = visualiser files, X = secrets.
"Person" keys end `:<username trimmed, lowercased>`.

| Setting | Key | Store | Default | Person | Synced | Advanced |
| --- | --- | --- | --- | --- | --- | --- |
| Colour | theme | S | system | yes | Profile list | no |
| Only on this device | theme_here | D | off | yes | no | yes |
| Even out volume | replay_gain | S | unset (auto at 80%) | no | no | yes |
| Keep the screen on | keep_awake | D | off (TV on) | no | no | yes |
| Play in the background | plays_in_background | D | on | no | no | yes |
| One queue | one_queue | D | on | no | no | yes |
| Let anyone play here | anyone_plays | D | off (TV on) | no | no | yes |
| Save mobile data | save_mobile_data | S | off | no | no | yes |
| Download on Wi-Fi only | wifi_only | S | on | no | no | no (Downloads page) |
| Ask who's listening | ask_who | D | off (TV on) | no | no | no |
| Lock | locks | X | none | yes | never | yes |
| Client certificate | client_cert_alias / client_cert_file | D / X | none | no | never | yes |
| Hide the kids' playlists | hide_kids_playlists | S | on | yes | yes | yes |
| Playlist order | playlist_sort_default | S | artist:asc | yes | yes | yes |
| Missing lyrics online | lyrics_lookup | S | off | yes | yes | yes |
| Others' private playlists | others_private_playlists | S | off | yes | yes | yes |
| Report problems | bad_reports:url\|user | S | off | per server | no | yes |
| Hide the report playlists | hide_bad_playlists | S | on | yes | yes | yes |
| Automatic updates | auto_update | S | on | no | no | no |
| Beta versions | betas | D | off unless a beta | no | no | yes |
| Advanced settings | advanced_settings | S | off | yes | yes | is the switch |
| Track info / performance | show_info / show_stats | V | on / off | yes | no | yes (page) |
| Favour quality | quality_first | V | off | no | no | yes (page) |
| Private listening (inverted) | share_listening | S | on | yes | yes | elsewhere |
| Playlists, Albums, Artists order | playlists_sort, album_sort, artist_sort | S | recent, name, name | yes | yes | elsewhere |
| Grid / Shared filter | library_grid / library_shared | S | off / off | yes | yes / no | elsewhere |
| One playlist's order | playlist_sorts | S | follows default | yes | `sort.<id>` | elsewhere |
| Recent searches | recent_searches | S | empty | yes | no | elsewhere |
| Clean mode | clean_mode | D | off | yes | no | elsewhere |

## Must match other devices byte for byte

- Synced names are the preference names above, plus `sort.<playlist id>`, `star.<stock key>`,
  `wrapped.<year>`, `played`, `picture`. Only `theme` and `picture` go in `Seidr: Profile` (public);
  the rest in `Seidr: Settings` (private).
- Values: switches are JSON booleans, the others JSON strings. Entry `{"v":<value>,"t":<epoch ms>}`, null = back
  to default. Document `{"v":1,"at":<ms>,"set":{...}}`, one per line, newest first, at most 2 earlier ones.
  Never write over a document with `v` above 1. Keep unknown names. Merge rules: ACC area.
- Only what someone chose is sent, never a default: writing defaults would beat real choices elsewhere.
- Colour keys, and `hue:<one decimal, dot>` for a system colour sent with music.
- Order keys `title:asc`, `plays:desc`; bare keys from old versions still arrive.
- `share_listening` is true when sharing: the opposite of "Private listening".

## Depends on

- ACC: accounts, locks, secrets, settings sync, certificate. CON: Connect, "ready while closed". PLY: loudness, stream
  quality, screen rest, online lyrics. SHR: one queue, listening. SYN: Wi-Fi only, notifications. SMT: reports,
  deleted playlists. VIS: visualiser page. LIB: theme colours, sorts.
- Asked twice on purpose: always dark (also LIB), play by name (also PLY). Closing the window: PLY, ACC, SYN and
  CON each ask part of it; one answer should settle them together.

## Traps

- Account switch order: put the last one's things away, load every per-person value, then publish the login. Force
  reporting off in between or Bad: playlists get made on the wrong server.
- A key store that fails for now is not a sign-out. Deleting downloads on it was a real bug (1.20.0).
- Android's "metered" test also guards Wrapped!, warming playlists, presets, and queue sharing: use one helper.
- Rust does not unwrap IPv4-mapped IPv6 addresses as Java does: `::ffff:192.168.1.20` must count as private.
- Flatpak needs `--allow=bluetooth` for Bluetooth sockets; talking to BlueZ alone isn't enough.
- A Flatpak can't read the journal, so our own log file has to exist from the first release or bug reports are blind.
- Copying a home folder copies the Connect identity with it: tie the `device` store to the machine.
- The certificate link carries a private key and its password: never log arguments or activation URIs.

## Translations to gettext

- 879 entries in English: 854 to translate (830 strings and 24 plurals), 25 fixed. All 25 languages complete.
- Script it: msgctxt = Android name, msgid = English, XML comment = extracted comment, unescape `\'` and `\"`,
  `%1$s` to a named placeholder, `%%` to `%`. Check with `msgfmt --check`.
- Folder names: b+zh+Hans to zh_CN, b+zh+Hant to zh_TW, pt-rBR to pt_BR, pt-rPT to pt_PT, b+es+419 to es_419
  (needs mapping from es_MX and the rest; gettext won't find it).
- Plural-Forms, in the order the converter must write the forms:
  - ja ko zh_*: one form (other). da de el fi hu nb nl sv tr: `n != 1` (one, other).
  - fr, pt_BR: `n==0||n==1 ? 0 : n%1000000==0 ? 1 : 2` (one, many, other).
  - ca es es_419 it pt_PT: `n==1 ? 0 : n!=0&&n%1000000==0 ? 1 : 2` (one, many, other).
  - cs: usual three (one, few, other); drop many. pl ru uk: usual three (one, few, many); drop other.
  - ro: `n==1 ? 0 : n==0||(n%100>=1&&n%100<=19) ? 1 : 2` (one, few, other).
- `many` differs from `other` in 4 of the 24 plurals in those seven languages (French "de minutes").
- 29 strings in the whole app name Android, phones, tapping, Wi-Fi or TVs; 13 are this area's.

## Android tests to share as vectors

VersionsTest, ChangelogTest (parser), LogExportTest, PlainHttpTest, OlderAndroidTest (addresses, read limit),
PermissionRulesTest. SyncedRulesTest belongs to ACC but is the one that protects settings between devices.

## Looks like an Android bug, or the docs disagree

1. Updater: a failed check still starts the 30-minute wait, though its comment says "the next resume tries again".
   The same goes for one held back by mobile data: joining Wi-Fi doesn't offer it until 30 minutes are up.
2. Check for updates: if the install itself fails, the toast says "You have the latest version", and an update that
   was waiting is dropped from the offer.
3. Updater's comment says "Check for updates always works"; since 1.21.0 the row is hidden with automatic checks off.
4. `wifi_only`, `replay_gain`, `save_mobile_data` and `auto_update` are about the device but sit in the backed-up
   `settings` file, against CLAUDE.md's "anything per-device in `device`".
5. Even out volume can't go back to automatic once touched, though its hint goes on about tags.
6. `normaliseUrl` is case-sensitive: `HTTPS://host` becomes `http://HTTPS://host`.
7. VisPrefs' comment says loved presets come up "about one time in ten"; the app and changelog say 25 times as often.
8. The shared log can still hold song, album and playlist names; its text doesn't say so.
