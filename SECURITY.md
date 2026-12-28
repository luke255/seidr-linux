# Security

## Supported versions

Only the latest release. Fixes ship as a new one, which comes with your other Flatpak updates or with `flatpak update`.

## Reporting a vulnerability

Please report privately, through GitHub: this repository's **Security** tab, then **Report a vulnerability**. Don't open a
public issue. You'll get a reply as soon as I've read it, and credit in the release notes if you'd like it.

If it affects the Android app too, one report in either repository is enough.

## In scope

- **The app itself**: how it stores your login, talks to your server and handles what the server sends back.
- **Playing on and signing in other devices, and sharing a queue**: the protocol used on the local network and over
  Bluetooth, its codes and keys, and anything that lets someone nearby control a device, read a login or sign a device in
  without being allowed to.
- **Kids' accounts**: any way for a kid's device, as Seiðr runs it, to show or play something the grown-up's lists don't allow.
- **The Flatpak and its repository**: anything that could get a build installed that I didn't sign, or that gives the app
  more of your computer than it needs.

Your Navidrome server, your desktop, Flatpak itself and the libraries Seiðr uses are out of scope here; please report those to
their own projects.

## What kids' accounts do and don't promise

Kids' accounts filter **this app**. A kid's device signed in through Seiðr shows and plays only what the grown-up's
`Seidr: Kids` playlists allow, and fails closed when it can't tell. They don't restrict the kid's Navidrome account: with its
password, a kid could use Navidrome's web player or any other app, which filter nothing. So keep the password to yourself.
That isn't a vulnerability in Seiðr.
