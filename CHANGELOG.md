# What's new in Seiðr for Linux

Newest first. Each version's list is what the app shows under What's New, and what its release notes say. Write for
people using the app: what changed for them, not how. A version gets a `released:` comment with its date when it's
released.

## 0.3.0

<!-- released: 2027-01-01 -->
- Smart playlists can use more about a song: its album's and artist's rating, star and play count, when its file was changed, its language, codec, sample rate and bit depth.
- A rule can look for what "is missing" or "is present", such as songs with no genre.
- A smart playlist's limit can be a percentage of the songs that match, as well as a number of songs.
- In a smart playlist's rules, one about a playlist says that the song "is in" it or "isn't in" it. It said that the playlist "has the song", followed by the playlist's name.
- A rule with a range that ends before it starts can't be saved by mistake: Seiðr asks you to check it.
- Date added, Last played and Date loved no longer offer "is" and "is not" a date. Your server keeps the time as well as the day, so those never worked. Rules that have one keep it.

## 0.2.1

<!-- released: 2027-01-01 -->
- Fixed: if you started music just as it moved to another of your devices, it could stop again straight away.

## 0.2.0

<!-- released: 2027-01-01 -->
- Song radio plays a song and then others that sound like it: choose Start song radio in a song's menu. Your server needs Navidrome's AudioMuse-AI plugin, or another like it. Without one, it isn't in the menu.
- Journey to another song, in the same menu, plays songs that lead little by little from one to the other. It needs the plugin too.
- Artists have a Similar artists row, if your server knows any.
- If the song is already playing when you start its radio, or a journey from it, it plays on and only what comes after it changes.
- Quit is in the main menu. Closing the window leaves the music playing; this stops it.
- Home's Playlists row shows the playlist you played, not the folder it's in.
- A playlist in a folder shows the folder's picture until you give it one of its own.
- A folder's page lists its playlists in rows, with a picture only for the ones that have their own.
- In a folder, the arrow keys go on from its playlists to its songs, and Enter opens a playlist.
- On the queue's last song, Now Playing no longer leaves an empty space where Next was.
- Back up settings and Restore settings, in Settings → Backup and connection with Advanced settings on, save your settings and this computer's to a file and put them back. Seiðr for Android can read it too. There are no passwords or PINs in it.
- Music you send to this computer from another of your devices no longer takes over the whole window: your library's still there, and it stays signed in afterwards.
- Settings has new sections, so related things are together: Kids and guests are with Accounts, playlist order and the visualiser with Appearance, reporting problems with Library, and Your devices has One queue on all your devices, Let anyone play here and the firewall. Nothing you've set has changed.

## 0.1.5

<!-- released: 2026-12-30 -->
- If a speaker or TV can't get its music because of this computer's firewall, Seiðr now says so and shows what to do, for your
  kind of firewall. Where it's firewalld, as on Fedora and openSUSE, there's a button that does it. It's also in Settings →
  Connection → Firewall.
- Your phone can sign this computer in and play on it even if a firewall is in the way, with nothing to set up. The
  phone needs the newest Seiðr too.

## 0.1.4

<!-- released: 2026-12-29 -->
- Settings → About now opens the About window, with what's new, the version and Say hello, instead of repeating some of it.
- Now and then a song, most often an MP3, stayed silent for ten seconds and was then skipped. It starts now.
- A device could go missing from Play on if it was found just as you signed in.
- Music sent here from another device sometimes didn't notice that its queue had ended, and so never let go.

## 0.1.3

<!-- released: 2026-12-28 -->
- Logging in for the first time tells you about the few playlists Seiðr keeps on your server, before it makes any. Other
  apps show them.
- Seiðr has no analytics, so if you'd like me to know you use it, there's now a Say hello link in About Seiðr, under
  Details. It opens a discussion on GitHub. If you run your server, Featured on Home mentions it once
  too.

## 0.1.2

<!-- released: 2026-12-28 -->
- Home has a Featured section at the top, for what's worth a look now. Right-click anything in it to hide it.
- Seasonal playlists: choose Seasonal in a playlist's menu and say which days of the year it's for (25 November to
  25 December, say). It's in Featured then, every year, for everyone you share it with. Hide it and it's back next time.
  Library has a Seasonal filter once you have one.
- If you run your server, you can feature one of your playlists for everyone: choose Feature in its menu. It lasts a week,
  and Seiðr says which day it ends.
- Every year's Wrapped! is now in a folder called Wrapped with your other playlists, instead of a row at the bottom of Home.
  This season's is in Featured until the end of January.
- An icon in the menu bar. Its menu has the song with its cover and how far it's got, play, skip and love. Your desktop
  has to support it: GNOME needs an extension, such as AppIndicator. Switch it off in Settings → Playback and downloads,
  with Advanced settings on.
- Add to playlist goes through your folders: press one to open it there and then. Searching still looks through them all.
- "The" no longer counts when sorting by name, so The Beatles are under B. Your server's own list of words to ignore is
  used, which on Navidrome has "A", "Los" and "Les" in it too. Albums, artists and songs also skip any punctuation they start
  with.

## 0.1.1

<!-- released: 2026-12-28 -->
- What you're playing no longer goes missing for the others when two of your devices change at the same moment.
- Listening together: nobody drops out when the music goes to another of your devices and straight back.
- On a slow connection, a playlist you've just changed no longer goes back for a while to how it was before.
- Changing the queue no longer stops the window for a moment on a computer with a slow disk.
- Signing out no longer waits for a server that doesn't answer, and you can sign in again straight away.

## 0.1.0

<!-- released: 2026-12-28 -->
- The first Seiðr for Linux. Log in to your Navidrome server and play your music, in a window of any size, with your media
  keys, and with the window closed if you like.
- Home, Library and Search: your playlists, albums, artists and songs, what's new on your server, and what you play most.
- Playlists: make them, put them in order, or have smart ones fill themselves.
- Downloads: switch Download on for a playlist or album, and it plays with no connection and keeps itself up to date.
- Lyrics that follow the song, on Now Playing.
- Accounts for the kids and for guests: the kids' only play what you've approved.
- Forgotten a code? Take the lock off from another device you're signed in on, for yourself or for your kids.
- One queue on all your devices: carry on where you left off, or play on another device running Seiðr. Your devices recognise
  each other, so there's no code to compare, and nobody else on your network can pass for one. Android devices need
  Seiðr 1.22 or later for it.
- Listen together: ask to join what somebody else on your server is playing, or let them join you. Everyone can play,
  skip and add songs, and it sounds on one device.
- Wrapped!: your year in music, every December. A story to watch, a playlist of the year's songs, and a card to share.
- Share as picture: a song, album or playlist as a picture to copy, save or drag out.
- The visualiser: thousands of MilkDrop presets that move with your music. It fills the window, and F11 the screen.
- Full screen for the whole app: F11, or the main menu. F11, Escape or the button at the top gets you out.
- Play on Google Cast speakers and TVs. They get the music from your computer, so your login stays on it.
