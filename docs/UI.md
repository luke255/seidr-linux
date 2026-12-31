# How a screen is made

libadwaita's own widgets first, then the shared pieces in `crates/app/src/widgets`, and something new only when neither will do. See
them all, in every state, with made-up music:

```sh
tools/sdk.sh cargo build -p seidr --features gallery    # then run target/debug/seidr in tests/drive (docs/TESTING.md)
tools/sdk.sh cargo build -p seidr --features demo       # for pictures: what's different each time is fixed (`demo.rs`)
```

A new shared piece goes into `gallery.rs` in the same commit; `scripts/checks/gallery.sh` fails on one that isn't used there.

## The window

- `window.rs` is the frame: tabs in a side bar, or in a bar at the bottom under 600sp (`window.narrow()`); the player bar under
  everything; `sheets.rs` over everything (Wrapped!, Now Playing, the queue, full-screen art). Hidden while the queue's empty.
- Full screen is `win.full-screen` (F11). A header bar that can be at the window's top right corner gets `window.restore_button()`,
  the way out for whoever doesn't know the key; a `Page` has it already.
- `tab_pane.rs` is one tab: its first page, and pages opened from it. From 920sp the first page stays on the left. Opening from
  the left replaces what's on the right; opening from the right stacks on it. Never build your own two panes.
- `player.rs` keeps `playing()` and the bar's actions in step with `engine.queue`. Pages start music through `browse/play.rs`.
- `state.rs` is what the window shows of the rest: who's signed in, online, and `playing()`. Jobs set its properties; widgets follow.
  Setting an account with another id throws every page away and starts again.
- **Opening a page:** `nav::open(&widget, "album:123")`, or an action `nav.open::album:123` on a button or menu. The names are
  `core::route::Route`. Whatever covers the page closes by itself. `win.library::albums` is See all.
- **Something to lose on a page?** `page.hold(true)`, and `page.on_leave(..)` asks. Back, Escape, opening another, closing the
  window and Ctrl+Q go through it.
- **A page's ⋮:** `Collection::more()` has the menu; add a section of your own.
- **A new page:** a `Route`, and its arm in `screens::page`. A tab's first page: `screens::first`.
- Actions other jobs add to the window: `play-pause`, `next`, `previous`, `seek` (f64), `who`, `sign-in-device`, `sign-out`.
  Their buttons and shortcuts are there, and off until the action exists.
- **`win.` actions are gone until somebody's in**, whoever adds them, but for the few in `window.rs`'s `FOR_ANYBODY`. To reach one
  whether or not they are, `window.own_action(name)`; to take one away for good, `window.drop_action(name)`. What plays or changes
  something is a `win.` action, never `app.`.

**Something new to play** goes through `browse/play.rs`, or `connect::where_to::settle` if it can't: their music may be on another device, and
it asks where. Adding to the queue never asks. Play on is `win.play-on` (Ctrl+D); `win.volume-up` and `-down` (Ctrl+Up, Ctrl+Down) are
the volume of whatever's playing.

**Before the app** (`accounts/`): the picker, Log in, a lock's code, the keyring's page and "can't start" take the app's place, never cover it.
`engine.accounts` says which (`Stage`); `accounts::follow` draws it with `Window::show_start`. Another
device's music has `Window::show_visit`: Now Playing as the whole window with the queue over it, and only the actions in `FOR_VISITORS`.
What another device asks (`connect/`) shows over any of these, and stays when the page behind changes. What a notification or a
link opens goes through `Window::once_in`, so it waits for the code. People are drawn with `widgets::avatar`; a picture is chosen
and framed with `framing`. Whatever is one person's own is put up in `wear`, before their name.

## A page

```rust
let page = Page::new(window, title);
let list = list::rows(&store, ListOptions { header: Some(hero.widget.clone().upcast()), menu, activate });
page.set_body(&list);            // lists scroll and keep to a readable width by themselves
page.set_main(&play_button);     // where the keyboard lands
page.on_refresh(..);             // F5, Ctrl+R, Refresh in the menu. set_refreshing(true) while it's at it
page.loader().on_retry(..);
page.loader().ready();           // or failed(&error), or empty(icon, title, body, action)
```

Every page handles **all** of these:

- **Loading:** a page starts in it. The spinner waits 300 ms by itself.
- **Failing:** `core::load::Load::reloaded` says whether an error shows. A reload nobody asked for (`quiet`) that fails keeps what's
  there. Keep the engine's `Task` in the page: dropping it cancels, so there's no "cancelled" to show.
- **Nothing there:** `empty`, with the way out as its button if there is one.
- **Loading again**, keeping scroll and focus: on `engine.reloads(..)`, when the server's back, after an edit, and on F5. Change the
  `Item`s that changed, and splice the store for the rest; never rebuild the list.
- **Offline:** rows that can't play get `set_available(false)`. The Offline sign is the window's job, and waits a second.
- **A cover:** `page.tinted().show(look)` gives the page its colours (`theme/mod.rs`). Player bar and side bar keep the theme's.

A page lets go of its actions' closures when it's thrown away, so they may hold it. Anything else of its own that holds it (a signal of
something that outlives it) has to hold it weakly.

## Which piece

| For | Use |
| --- | --- |
| Anything whose length the server decides | `list::rows` or `list::grid` of `Item`s. Never a `ListBox` or a loop |
| The top of an album, playlist or artist | `Hero`, as the list's `header` |
| A few dozen cards under a hero, in the same list | `tiles::new` in `Collection::under` |
| The same as rows: a folder's playlists | `tiles::rows` |
| Cancel and Done in a header bar | `fit::button`: an icon where the words don't fit |
| A row of cards that slides sideways | `shelf::new`; it goes away while it's empty |
| Playlists / Artists / Albums over a page | `switcher::new` |
| A dialog whose contents grow or shrink while it's open | `tall::fits` |
| A picture | `Cover`: square, or `round` for an artist |
| "You're offline", and what there still is | `offline::note` at the top |
| The big cover you can swipe | `CoverPager`, fed by `core::art_pages` |
| How far a song's got | `Scrubber`: wavy, seeks once it's let go of. Move it from a frame clock with `core::song_clock` |
| Synced lyrics | `now_playing/lines.rs`, `Lines::new(.., interactive)`: false only follows, for the visualiser |
| A song dragged from a list | `ListOptions::dragged`; `widgets::swipe::drop_songs` takes them |
| Songs dropped on a row or card | `ListOptions::dropped`: which take them, and what then |
| Rows that are moved about | `Reorder`, over the list and its store: a handle on each, and Alt+Up and Down |
| A picture placed in a square or circle | `framing::choose`, `ask`, then `render` |
| Something that goes on moving | `wrapped::Moving`: stops when it's covered, scrolled away or minimised, or animations are off |
| A picture somebody can copy, save or drag out | `picture_card::CardView` and `share_button`; the dialog is `picture_card::share` |
| A Wrapped!'s cover | Nothing to do: `pictures` draws ids from `wrapped::cover::id` (`line::playlist` gives them), and `Cover` moves them |
| A built-in playlist's sign for a cover | `Item`'s `sign` with its `icon` |
| Changing a playlist | `edit::…`: asks, sends, says how it went, with Undo. `edit::rights` is who may do what |
| "Removed", with Undo | `window.toasts().edited(..)`, or `say`. One at a time, over whatever's in front |
| Settings | `Preferences::add(Part, &row, Shown)` in `preferences::fill`: every row says whether it's Advanced. A number: `widgets::number_row`, as libadwaita's isn't read out |
| Who else is listening | `listening::watch(&page, ..)`, which asks the server only while the page shows; `People` for a few overlapping pictures |
| Somebody else's queue | `state.in_anothers()`, and `together::only_adds` for a kid in one: refuse with `together::words`, never hide. `together` has the dialog, requests and the line under Now Playing's buttons |
| A right click, long press or Menu key that isn't a menu | `list::on_menu_press` |
| A question | `adw::AlertDialog`; what can't be undone is `Destructive` and never the default |

- **Covers:** `item.set_picture(..)`, which is asked when a row comes on screen and let go of when it leaves. `set_cover` on every
  item of a long list kept 400 MB. Ask for the size shown (times the scale factor), and check `item.is_shown()` when it arrives.
- **Never swap a `ListItem`'s child in bind**: GTK crashes. Build it in setup.
- Unbinding undoes everything binding did: handlers, bindings, requests.

## Rules

- **Icon buttons need a tooltip** (it's also their name to a screen reader), or an accessible label. So does a slider or a dot.
- **Keyboard:** everything that works by mouse works by keys. Tab reaches it, Escape goes back one step, focus returns to what opened
  it. A menu is on ⋮, right click, long press, Menu and Shift+F10: `ListOptions::menu` does all five.
  `ListOptions::swiped` is a swipe to the right by touch, or the middle button: a song joins the queue. New shortcuts go in the
  table in `shortcuts.rs`, which also makes the shortcuts window. Space plays unless you're typing or on a button.
- **Text up to 200 %:** breakpoints in `sp`, widths of text in CSS `em`, no fixed heights, and nothing cut that could wrap. Titles
  ellipsize. At 360 px and 200 % it must still fit: libadwaita logs "exceeds" when it doesn't.
  `widgets::let_wrap` lets a button's words take two lines, `two_buttons` puts a dialog's pair under each other, `end_buttons` a row's
  buttons under it, and `page.title_gives_way()` a title under a crowded header. Words that wrap need `WrapMode::WordChar`: one long
  one is enough to be too wide.
- **Animations off:** use libadwaita's animations, which obey the setting. Nothing moves for ever, and nothing moves while unmapped.
- **Colours** only from libadwaita's variables (`var(--accent-color)`). Look in light, dark and high contrast.
- **Corners** 12 px on a card or highlight; what's inside it, 12 minus the padding.
- **Text** through `tr!`, in all 25 languages, whole sentences. Names from the server are never markup: escape them for a `StatusPage`'s
  description (its title isn't markup) or
  toast. It's "Settings", never "Preferences".
- **Nesting an `AdwNavigationView`** in another swallows touches: see `let_touch_through` in `tab_pane.rs`.

## Before a row is built

360, 800, 1280 and 1920 wide; light and dark; 100 % and 200 % text; German. Press everything with the driver, by mouse and by keys, and
read its log: a `Gtk-CRITICAL` or `Adwaita-WARNING` is a bug. Hold a key 0.08 s (`hold=0.08`) to open a menu with it: the desktop won't
open one for a key that's already up.
