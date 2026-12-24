# What the tvOS port dropped

Every row of `areas/*.tsv` was judged against the tvOS app's source as it stood on 24 December 2026, uncommitted work included. The verdicts and evidence are in `tvos.tsv`. This comes from reading the code: nothing was run on an Apple TV.

| Status | Rows | Meaning |
| --- | --- | --- |
| yes | 575 | Does what the row says |
| partial | 228 | There, but some of it isn't |
| missing | 287 | Not there, and no reason is written down |
| impossible | 372 | tvOS can't, or its CLAUDE.md or README says it was decided |
| not-applicable | 153 | Android's own business, or something Android hides on a TV too |

Most of "impossible" is three decisions: no downloads or sync, never sending music to another device or joining a queue, and no Cast. The Linux port shares none of them, so those rows need building from Android, with no tvOS version to look at.

## What a person would notice

Row ids are in brackets.

### Things that go wrong

- Signing out opens the next person's account straight away, without the picker or their code (ACC-032).
- Typing the guest account's password makes it an ordinary account with no kids' filtering (ACC-044).
- When headphones drop out, the music carries on out loud through the TV (PLY-018).
- Shuffle always starts with the first song of the list (PLY-038).
- Clear empties the rest of the album or playlist, not just what was queued by hand (PLY-046).
- A song can hang on buffering for ever: nothing gives up on it (PLY-024).
- Saved songs are kept by id alone, so two servers could mix them up, and a replaced file is never noticed (PLY-026).
- Clean mode that came on for a kid stays on if the app closes while they're in the queue (SHR-133).
- What the guest account may play is read once, so later changes on the server don't reach it (ACC-119).
- The screen saver can start over the visualiser and the Wrapped! story (VIS-004, WRP-065).
- After a forgotten code, the password opens the account but leaves the lock on (ACC-056).
- A phone using its system colour isn't understood, so its music plays in the wrong colour (LIB-206).
- People without a picture change colour each time the app starts (ACC-060).
- Presets hearted by someone playing from their phone are saved to the signed-in person (VIS-118).
- A preset once judged too heavy can never come back (VIS-115).
- The Wrapped! countdown gives away number one (WRP-077).

### Playlists and library

- Smart playlists can't be made or edited, and your own can't even be renamed, shared or deleted (SMT-001 to 044).
- No Undo after adding, removing or deleting anything (SYN-133, 136, 142, 152).
- No Earlier versions, no Recently deleted, so a mistake is permanent (SMT-048 to 064).
- No Save a copy (SYN-150).
- Adding a song that's already in the playlist adds it again without asking (SYN-135).
- No sorting of playlists, albums, artists or songs, and orders chosen on the phone are ignored (LIB-071 to 079).
- No list view, Shared filter or search inside Library (LIB-129, 130, 132).
- Search has no filters, Top result or recent searches (LIB-141 to 143, 145).
- Artist pages don't separate singles or Appears on (LIB-163).
- Loved is in the server's order, not newest first (LIB-059).
- An open album, artist or built-in playlist doesn't follow changes (LIB-038, SMT-092).

### Playing

- Songs in the queue can't be moved (PLY-152, 153).
- No fades on play, pause or skip (PLY-007 to 010).
- No reshuffle, and repeating plays the same order (PLY-050, 051).
- The queue hides earlier songs and never says who added one (PLY-147, 149).
- No online lyrics (PLY-141 to 146), and no timing nudge; nudges made on the phone are ignored (PLY-138, 139).
- Pressing play during the sleep timer's fade doesn't stop it (PLY-073).
- Volume levelling doesn't look at how much of the library is tagged, and untagged songs jump out (PLY-033, 035).

### When something's wrong

- The app never knows it's offline: no sign of it, no greyed-out songs, and each page waits for its timeout (LIB-010, 015 to 017, 108, 186).
- Nothing notices the server coming back (SYN-077).
- An empty Library section or a search with no results is a blank page (LIB-133, 146).
- Lyrics that couldn't be fetched say "No lyrics" (PLY-127).
- Covers that failed aren't tried again (LIB-198).
- A play the server refuses is sent again for ever (SYN-159).
- No warning about an unencrypted server address (ACC-041).
- A login that couldn't be saved or read looks like being signed out (ACC-071, 073).

### Other people and devices

- Signed out, nothing says a phone can play here or sign it in, though both work (CON-098 to 103).
- Who's listening shows no details, device or progress, and the strips can't be opened (SHR-045, 047, 048, 050 to 053).
- The queue shows no banner for private listening or clean mode, and the pills open nothing (SHR-059, 060, PLY-159).
- Join requests have no picture, and Menu counts as Not Now (SHR-076).
- One press of Menu ends a guest's music (CON-084).

### Wrapped! and the visualiser

- No Wrapped! is ever made, so without a phone or an outside tool there isn't one (WRP-019 to 035).
- No card on Home: the story just starts there (WRP-036 to 038).
- No moving cover, ribbons or confetti (WRP-043, 047, 052 to 054).
- The story's music has no fades, sound button or answer to a song that fails (WRP-086, 090, 091).
- The visualiser has no Favour quality, performance display or preset preview (VIS-060, 112, 116).
- The logo doesn't part or react as it should (VIS-100 to 102).

### Settings

- English only (SET-128).
- No Advanced settings (SET-009).
- No client certificate, so servers that ask for one can't be used (SET-039).
- No switches to show the hidden playlists, or to skip the picker (SET-044, 047, 052, 055).
- No What's new, no licences page (it ships LGPL code) and no log to share (SET-117, 119, 123).
- A profile picture can't be removed or taken from a cover, though neither needs photos (ACC-066, 067).

## What kinds of thing got lost

1. **Whole features, without a word.** Smart playlists, playlist history, online lyrics, the Wrapped! maker and client certificates are missing, and CLAUDE.md doesn't mention it. *For Linux:* no row is dropped without a written reason that Luke has agreed.
2. **One decision that took its neighbours with it.** "No photos on an Apple TV" also lost Remove picture and Use as profile picture. "No offline" also lost the Offline sign, the server check and the stall rule. *For Linux:* when something is ruled out, go through each row near it separately.
3. **Error, empty and offline states.** The working path was ported; what happens when it fails often wasn't. *For Linux:* a screen isn't done until its loading, empty, failed and offline states are.
4. **The last items in a menu, and what a press opens.** Labels, pills and strips are drawn, but open nothing. *For Linux:* check every menu item by item, and every press, long press and right click.
5. **Rules at the edges.** Main rules were ported with their tests and match well. Lost were those joining two parts: signing out and locks, clean mode and restarts, guests and saved data. *For Linux:* test switching person, restarting and losing the network with each feature on.
6. **Rules ported but never connected.** `EditRules.undoRemove` and `Listener.positionAt` exist, and nothing calls them; settings are synced that do nothing. *For Linux:* passing unit tests isn't enough. Each row needs a check from the screen, and unused code should be looked for.
7. **Refreshing.** Many things are fetched once and never again. *For Linux:* for each thing shown, write down what makes it reload.
8. **Finish.** Fades, slides, reshuffle, moving covers. *For Linux:* give them rows and a pass of their own.

What went well shows the same thing from the other side: queue sharing, one queue per person, the Connect protocol, built-in playlists and Wrapped! reading are close to complete. Those are the parts that had pure rules with tests on Android to copy.

## Less certain

- Whether tvOS's screen saver counts as leaving the app (SET-087), and how a 50 Hz TV affects the visualiser (VIS-046), need a real Apple TV.
- "Host only" is counted as impossible because CLAUDE.md decides it. The platform would allow most of it.
- Rows for smart playlists and settings split one missing feature into many, so the count of missing rows overstates the number of features.
