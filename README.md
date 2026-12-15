<p align="center"><img src="assets/logo-256.png" width="128" alt="logo"></p>

<h1 align="center">OpenMine (One Click 24)</h1>

<p align="center"><b>Run a Minecraft Bedrock server 24/7 on your own Windows PC: completely free, and your friends join it from Xbox through the friends list.</b></p>

<p align="center" dir="rtl">شغّل سيرفر ماينكرافت بيدروك 24/7 على حاسبتك، مجاناً بالكامل، وأصدقاءك يدخلون عليه من الإكس بوكس من قائمة الأصدقاء.</p>

---

## What it does

- Downloads and runs the official **Minecraft Bedrock Dedicated Server** for you.
- Signs a second Xbox account in as a small bot, so your world shows up in your friends' **Friends** tab on Xbox, PlayStation, Switch, phone and PC. No IP addresses to type.
- Keeps the server alive 24/7: restarts it if it stops, keeps the PC awake, backs the world up every day.
- Many worlds, many Xbox accounts, one window. Players, roles, allow-list, game rules, add-ons, backups and the server console, all with buttons.
- Checks your network (normal router or CGNAT) and tells you exactly what to fix when friends cannot join.
- One small program, written in Rust with no third-party libraries. Made to run on weak PCs.

## Download

1. Open [Releases](../../releases/latest) and download **`oc24.exe`**.
2. Run it. It offers to install itself in `C:\MinecraftServer\app` and adds a Start menu and desktop shortcut.
3. The first-time setup walks you through: choose a server version, create or import a world, sign in the bot's Xbox account, check the network.

Windows 10 or 11, 64-bit. Use a **second** Xbox account for the bot, not your own.

## How friends join

Your friend adds the bot account as a friend. The world then appears in their Friends tab; they click it and join.

If your internet is behind **CGNAT** (common on mobile and some home ISPs), friends outside your home cannot reach the server directly. The app detects this and helps you set up a free [playit.gg](https://playit.gg) UDP tunnel.

## Build from source

```
cargo build --release
```

Needs the Rust MSVC toolchain (`x86_64-pc-windows-msvc`). The programs are `target/release/oc24.exe` (the app) and `oc24cli.exe` (command line).

## License

GPL-3.0. The Xbox friends-list part was written with reference to [MCXboxBroadcast](https://github.com/MCXboxBroadcast/Broadcaster) (GPL-3.0).

Not affiliated with Mojang or Microsoft. Minecraft is a trademark of Mojang Studios. The server program is downloaded from minecraft.net by the app and is never included here.
