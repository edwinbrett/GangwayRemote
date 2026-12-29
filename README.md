<picture>
  <source srcset="src/assets/logo-on-dark.svg" media="(prefers-color-scheme: dark)">
  <img src="src/assets/logo-on-light.svg" alt="Gangway Remote" width="420">
</picture>

A desktop app for RDP, VNC, SSH, Telnet and serial sessions, web pages and managing Windows computers, with credentials from 1Password or Bitwarden. Built with Rust, Tauri 2, IronRDP and russh.

## Install

On Windows, download `Gangway Remote_<version>_x64-setup.exe` from [Releases](https://github.com/edwinbrett/GangwayRemote/releases) and run it. It installs for your own Windows account, without administrator rights, and a newer setup file upgrades the app in place. If Microsoft's WebView2 is missing, setup downloads it; Windows 11 comes with it. The setup file isn't signed, so SmartScreen may warn about it.

Uninstall it in Windows **Settings > Apps**. Your connections stay on the PC unless you tick the box to delete the app's data.

There is no setup file for macOS or Linux. The app is written to run there too, but has to be [built from source](#build-from-source), and hasn't been tried.

## 1Password

Install the [1Password CLI](https://www.1password.dev/cli/get-started/) and turn on **Settings > Developer > Integrate with 1Password CLI** in the 1Password app. In a connection or folder, set **Credentials** to **1Password** and choose an item.

Only `op://` references are saved. Secrets are read when you connect. Saving a plain password is refused.

### SSH keys

To sign in over SSH with a key that never leaves 1Password, turn on **Settings > Developer > Use the SSH Agent** in the 1Password app, and set **SSH key** to **1Password SSH agent** in a connection or folder. 1Password asks you to approve, and only for a key the server has already said it accepts. On Windows, the service **OpenSSH Authentication Agent** has to be stopped and disabled, because both use the same address.

With **Any key the server accepts**, at most five keys are tried, since servers hang up after a few refusals. If you have more, choose the key for that connection. Only its name and fingerprint are saved. The agent offers keys from your Personal, Private or Employee vault unless you [set it up otherwise](https://www.1password.dev/ssh/agent/).

## Bitwarden

Install the [Bitwarden CLI](https://bitwarden.com/help/cli/) and sign in to it once, by running `bw login` in a terminal. For a server of your own or in the EU, run `bw config server` with its address first. Then set **Credentials** to **Bitwarden** in a connection or folder, and choose a login or an SSH key.

The first time Gangway Remote needs an item, recent versions of the CLI unlock with Windows Hello or Touch ID through the Bitwarden desktop app. That takes desktop app 2026.9 or later, not from the Microsoft Store, running and with **Settings > Security > Unlock with Windows Hello** (or Touch ID) turned on. Otherwise Gangway Remote asks for your master password and hands it to the CLI. It keeps only the session key that the CLI returns, in memory, until you close the app or choose **Lock Bitwarden** in the gear menu. Unlocking the CLI in a terminal ends that session, and this app then asks again.

Only `bw://` references are saved: the item's id, and its name so that you can recognize it. Changes in Bitwarden can take up to 15 minutes to be noticed.

For keys that never leave Bitwarden, turn on **Settings > App settings > Enable SSH agent** in the Bitwarden desktop app and set **SSH key** to **Bitwarden SSH agent**. This doesn't need the CLI. On Windows only one SSH agent can run at a time: the one of 1Password, of Bitwarden or of Windows.

## Quick connect

Type an address in the search box to connect without saving: `server`, `user@server:2222`, `ssh://server` or `[2001:db8::1]:3389`. An address with `http://` or `https://` opens as a web page. `COM3` or `/dev/ttyUSB0` opens a serial port at 9600 baud. Enter uses the protocol you used last, unless the address or port says otherwise. Right-click the tab to save the connection.

## Jump hosts

To reach a server through another one, set **Jump host** in its connection to an SSH connection you have saved. Set it on a folder to use it for everything inside. RDP, VNC, Telnet, web pages and managing Windows computers work too, and a jump host can have a jump host of its own. Each one signs in with its own saved credentials, so the servers behind it never see them, and it only passes on what is already encrypted, except for Telnet, most VNC and pages at `http://`.

The jump host's SSH server has to allow TCP forwarding. Host names are looked up from the jump host, not from this computer. A server's identity is remembered together with the way it was reached, so you are asked to trust it again after setting or changing its jump host.

## RD Gateway

To reach a server through a Remote Desktop Gateway, set **RD Gateway** in an RDP connection, or on a folder for everything inside. By default you sign in to the gateway as you do to the server; choose other **Gateway credentials** if they differ. You are asked to trust the gateway's certificate the first time, before anything is sent to it, and then the server's own.

If the gateway forbids sharing the clipboard or folders, Gangway Remote doesn't offer them to the server. A connection can use a gateway or a jump host, not both.

## Full screen and several displays

**Full screen**, at the right of a desktop's tab strip, fills the display that the window is on. Right-click an RDP tab for **Full screen on all displays**: the server is told how they are arranged, so windows there maximize on one display, as they do here. **Open in full screen on all displays** in a connection does that each time it connects.

Move the pointer to the top edge of the main display for the bar with **Leave full screen**, or press Ctrl+Alt+Break. The tab then goes back to the window it came from, still connected, and does so by itself when the session ends. Alt+Tab and the Windows key stay with this computer.

Older servers (Windows Server 2012 and before) can't change the arrangement of a running session. There, use the setting in the connection, or the picture is only scaled to fit.

## Sound over RDP

What the server plays is heard here. Set **Sound** in the connection to play it there instead, or not at all. The microphone isn't passed on.

## Sharing folders over RDP

Right-click an RDP connection and choose **Local folders** to let its server use folders of this computer. They appear there under **This PC** when you next connect. Untick **The server can also change and delete files** for folders that it should only read.

**Whoever controls that server can read what you share, and change or delete it unless you untick that**, so share a folder made for the purpose rather than a whole drive. Nothing outside the folder can be opened from there, not even through links inside it.

The choice is kept on this computer only, and never goes into a shared folder's file: nobody else can decide which of your files a server gets. If the connection's address has changed since you chose, for example because a colleague edited it, you are asked again before anything is shared.

## Copying files over RDP

On Windows, copy files or folders in Explorer, click into the desktop and paste them there, or copy them there and paste them in a folder here. Text and images work the same way.

Files the server copied are only fetched when you paste them, and stop being available when the session ends, so keep the tab open until the copying is done. Names that Windows can't store are changed. It needs **Share the clipboard** in the connection, and a server that allows it.

## VNC

Signs in with a VNC password, with a Mac's own user name and password (Screen Sharing), or without any. Leave the user name empty for servers that only have a password. If a server offers encryption with a certificate (VeNCrypt X509), that is used first, and you are asked to trust the certificate.

**Most VNC servers encrypt nothing but the password, and that only weakly.** Your screen and everything you type can be read on the way, so on a network you don't trust, set an SSH server next to it as the jump host.

Keys are sent as the characters they type here, whatever the keyboard layout on the server. **View only** in the connection watches without sending keys, mouse or clipboard. The desktop keeps the server's size and shrinks to fit the pane.

## Serial

For consoles of switches, routers and other devices on a serial port or USB adapter. Enter the port, such as `COM3` on Windows, `/dev/ttyUSB0` on Linux or `/dev/cu.usbserial-1` on macOS, and the speed and other settings that the device uses. Most use 9600 or 115200 baud with the other settings left alone. Text that looks garbled means that the speed is wrong. If nothing appears, press Enter.

**Break**, at the right of the tab strip, sends a break signal, which many devices need to reach their boot menu or recover a password. If a USB adapter is unplugged, the session reconnects when it comes back.

On Windows, the console of a virtual machine works too: enter its named pipe, such as `\\.\pipe\myvm`. For Hyper-V, Gangway Remote has to run as administrator.

## Web pages

For the pages of routers, storage and other devices, or anything else you sign in to in a browser. Choose the type **Web** and enter the address; `https://` is assumed if you leave it out. Above the page are back, forward, reload and its address, which you can change. Links that ask for a window of their own open in a new tab.

If the connection or its folder uses 1Password or Bitwarden, **Fill sign-in** puts the user name and password into the page's form for you to check and send. It only does so on the site the connection is for, not where a link or redirect has led since. The sign-in box that some devices show over the page isn't a form, and has to be typed in.

Pages can't use this app's functions or see its data. They share cookies with each other, as in a browser, and stay signed in after a restart. To remove all of that, close the app and delete the `web` folder in `%LOCALAPPDATA%\app.gangwayremote.desktop`. For a device with a certificate of its own, the browser's warning is shown, and lets you go on.

A page is hidden for a moment while a menu or dialog lies over it.

Behind a jump host, a page and everything it loads comes from there, and `localhost` means the jump host. So do the browser's own requests, such as asking Microsoft whether a site is known to be dangerous. Each jump host has its own cookies, in folders beside `web` whose names start with `web-`, because the same address behind another one can be a different device. Only this app's browser can use the way through, and only while a page is open.

## Managing Windows computers

Four types of connection use Windows PowerShell, and work only from Windows:

- **PowerShell** opens a shell in the terminal, with tasks and broadcast as in the others. Leaving it ends the session.
- **Services** lists the services of a computer. Start, stop and restart them, or change how they start. Before stopping one, it says which others stop with it.
- **Hyper-V** lists virtual machines. Start, shut down, save, pause, reset, turn off or checkpoint them. **Console** shows a machine's screen in Windows' own viewer, which signs in with your own account.
- **Events** reads the event logs, newest first, by log, level and period. Choose an event to see its whole text. The list doesn't change until you press **Refresh**. Nothing in the logs can be changed or cleared.

Enter `localhost` for this computer. It is managed as you, so changing services or using Hyper-V there takes running Gangway Remote as administrator, or for Hyper-V being in the group Hyper-V Administrators. Most event logs can be read as you are, but not Security.

Other computers need Windows Remote Management, which is on by default on Windows Server and turned on elsewhere with `Enable-PSRemoting`. Leave the user name empty to sign in with your own Windows account. Without a domain in common, Windows refuses to sign in unless the computer answers over HTTPS (enter port 5986) or is on this computer's list of trusted hosts; the message then says how to add it. Only add computers on networks you trust, since Windows can't check that they are who they say.

Through a jump host, a user name is needed, and nothing has to be added to the trusted hosts. Windows signs in without Kerberos there. With port 5986 it still checks that the computer's certificate comes from an authority this PC trusts, but not that it is made out to that computer. Hyper-V's **Console** can't go through a jump host.

## Tunnels

An SSH connection can open ports on this computer that lead to places its server can reach, such as a database or an internal web page. Add them under **Tunnels** in the connection: with 15432 → `db.internal` 5432, a program here that connects to `localhost:15432` reaches the database. They open when the session connects, also after a reconnect, and close with it.

**Tunnels**, at the right of the session's tab strip, lists them and copies an address. It turns into **Tunnel problem** if a port is already taken, for example by a second tab of the same connection, or if the server couldn't connect to the other end. The rest of the session carries on.

Only programs on this computer can use a tunnel, not others on the network. But that is any program, without signing in.

## Reconnecting

When a working connection drops, the tab counts down and connects again by itself, for about a quarter of an hour. The password you typed is kept in memory for this until the session ends. It doesn't retry after a refused sign-in or a normal sign-out, and signing in is tried at most three times so that an account isn't locked. Turn it off per connection in the editor.

## Tasks

A task is one or more saved commands. Add them under **Tasks** in the gear menu, and offer each one on every SSH, Telnet, serial and PowerShell connection, on everything in a folder, or on a single connection. Run them from **Tasks** at the right of a session's tab strip or from the tab's menu. Right-clicking an SSH connection in the list can connect and run one as soon as the shell is ready.

The commands are typed into the terminal, followed by Enter, so whatever is in the foreground there gets them, after anything already typed on the line. A reconnect doesn't run them again. They are saved as plain text, so leave passwords out.

## Copy and paste in terminals

Right-click or Ctrl+V pastes. Ctrl+C copies while text is selected, and otherwise goes to the server as usual. Programs that use the mouse themselves, such as tmux or Midnight Commander, get the right-click instead; hold Shift to paste there.

## Broadcast input

With two or more SSH, Telnet, serial or PowerShell sessions in a window, **Broadcast** at the right of the tab strip types in several of them at once. It starts with the ones on screen, and you can add others. What you type or paste in any of them goes to all, and a task run in one runs in all. Sessions that take part have an orange border and tab, and **Stop broadcast** ends it with one click.

A session that loses its connection or moves to another window leaves the broadcast, and doesn't rejoin by itself. Mouse clicks aren't copied.

## Files

**Files**, at the right of an SSH session's tab strip, shows the server's files over SFTP, on the same connection and sign-in. Double-click or right-click to download, and drop files or folders from the desktop onto the panel to upload. Transfers go on while you use the terminal, change folders or move the tab to another window. Hiding the panel doesn't stop them, but closing the tab or losing the connection does.

Downloads go to your Downloads folder and never replace a file there: a second `notes.txt` becomes `notes (1).txt`. Names a server sends are made safe first, so a download can't land elsewhere. Uploads ask before replacing a file, and then write it in place, so its owner and permissions stay but a cancelled upload leaves it incomplete. Links are never followed when deleting, and links to folders are skipped when downloading a folder.

## Import

**Import from Royal TS, RDM or .rdp**, under the gear, reads `.rdp` files, Royal TS documents (`.rtsz`, `.rtsx`) and exports of Devolutions Remote Desktop Manager (`.rdm`, `.xml`, `.json`), and shows what it found before saving anything. Folders, addresses, ports, user names, key file paths, notes and the clipboard setting come across.

Passwords don't: these files encrypt them, and this app only keeps references to 1Password or Bitwarden. A Royal TS document that is encrypted as a whole or locked down has to be saved without that first. Kinds of connection this app doesn't have are listed as left out. Serial connections keep their port and its settings. VNC connections also keep their view only and clipboard settings. PowerShell and Hyper-V connections come from both programs, and Windows services and events from Royal TS.

Export from Remote Desktop Manager without a master key. It leaves out user names and domains unless **Credentials** is ticked; that also puts passwords in the file, so delete it after importing. Local SSH tunnels and RD Gateways come across too. VPNs and proxies don't, and the preview says how many connections use one.

## Shared folders

A team can use the same connections through an encrypted file. Right-click a folder and choose **Share with others**, or use the plus button to start an empty one. Put the file on a network drive, or in a folder that OneDrive or SharePoint copies to everyone's computer. The others choose **Open shared folder** and enter its password. The folder, its connections and the tasks for them then appear in everyone's list, and everyone can change them. To move something in or out, change its **Folder**.

- Changes arrive within a few seconds, or as fast as OneDrive copies the file. The word next to the folder says how it is doing: **Shared**, **Saving**, **Offline**, **Locked** or **New password**.
- Changes to different things are put together, even in the same connection. If two people change the same field, the one that reached the file first stays in use, and the other person is asked to choose. If one deletes something that another has changed, it stays.
- Without the file, the last version you had keeps working. Changes you make are kept on your computer and go into the file later.
- If OneDrive keeps two versions of the file, each computer puts its own changes back into the main one by itself. The extra copy can be deleted once everyone who made changes has opened the app again.
- For the same reason, putting back an old version of the file doesn't undo changes: computers that have newer ones add them again.

Passwords for servers aren't in the file, only `op://` and `bw://` references. Others need access to the same items: for 1Password, a shared vault, or an item with the same name in a vault that has the same name for each person. Host names, user names, notes and commands are in it. A jump host has to be in the same shared folder as what uses it.

The file is encrypted with AES-256-GCM, with a key made from the password by Argon2id. Your own copy, in the app's data folder, is encrypted the same way. The app asks for the password once after each start, or gets it from 1Password or Bitwarden if you choose an item under **Sharing**. When someone leaves the team, change the password there, and also the passwords of the servers: they may have kept an older copy. The name of your account on this computer is saved with your changes, for the others to see.

### Your own sign-in

If each person has an account of their own on the servers, right-click the shared folder, or a folder or connection in it, and choose **My sign-in**. It replaces the credentials there for you, and applies to everything inside that uses the folder's. It stays on this computer, and the others neither see it nor are affected by it.

## Panes and windows

Drag a tab to an edge of a session to split the window, onto another tab strip to move it there, or out of the window to give it a window of its own. Right-clicking a tab offers the same. Sessions stay connected throughout. Closing a detached window puts its tabs back in the main one, and closing the main window closes everything.

## Open sessions and appearance

A dot in the list marks connections with an open session, in any window: filled when connected, hollow while connecting and red once it has ended but its tab is still there. Several sessions are counted, and a closed folder shows whether anything inside it is open.

With no tabs open, the main pane lists the connections you opened last. Click one to connect, or right-click it for its menu. The list is only saved on this computer, and **Clear** empties it. Addresses opened with quick connect aren't in it.

**Appearance** under the gear icon has light and dark, five themes and any highlight color. It can also show connection types as text instead of icons, and give terminals the colors of the app. It applies to all windows, and is only saved on this computer.

## Build from source

Needs Rust, Node.js and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system.

```
npm install
npm run tauri dev      # development, with live reload
npm run release        # setup file in src-tauri/target/release/bundle/nsis
```

Unit tests: `cargo test --lib` in `src-tauri`, and `node --test e2e/shared.test.mjs e2e/layout.test.mjs e2e/quick.test.mjs e2e/tasks.test.mjs e2e/broadcast.test.mjs e2e/jump.test.mjs e2e/keysyms.test.mjs e2e/speaker.test.mjs e2e/look.test.mjs e2e/recent.test.mjs` for shared folders, the pane layout, typed addresses, tasks, broadcast input, jump hosts, VNC keys, sound, themes and recent connections.

End-to-end tests (Windows) drive the real window against local SSH, Telnet, RDP, VNC and web servers and stand-ins for `op`, `bw`, the SSH agent and other Windows computers. They use the clipboard and put back what was on it. Run `cargo build` in `e2e/testservers` and `e2e/fakeop`, and `npx tauri build --debug --no-bundle` here, then:

```
node e2e/run.mjs src-tauri/target/debug/gangway-remote.exe e2e/testservers/target/debug/testservers.exe e2e/fakeop/target/debug e2e/out
```

Add `bench` at the end to only time RDP over a simulated 50 Mbit/s link, or the start of a step's name, such as `files`, to only run that one. `real-displays` checks full screen on the displays that this computer has, and covers everything on them for a few seconds; the other steps pretend to have two small ones.

For a new version, change `version` in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and `package.json`, then run `npm run release`. Unlike `npm run tauri build`, it leaves the paths of your computer, and so your account's name, out of the app. It also has the setup file install the app's license, and those of the libraries as `THIRD-PARTY-NOTICES.txt` and `RUST-NOTICES.html` next to the app; it stops if a library has none, so its text can be added to `scripts/notices`. The first build downloads the tool that makes the setup file, NSIS.

## How it fits together

| Path | Purpose |
|---|---|
| `src/` | React UI: tree, tabs, editor, terminal and desktop canvas |
| `src/layout.ts`, `src/Workspace.tsx` | Panes, tab dragging and passing tabs between windows |
| `src-tauri/src/windows.rs`, `src-tauri/src/displays.rs`, `src/FullBar.tsx` | Extra windows, full screen, and tabs on their way to them |
| `src-tauri/src/model.rs` | Saved document, validation and credential inheritance |
| `src-tauri/src/import.rs` | Reads `.rdp` files and both Royal TS document layouts, and `import/rdm.rs` exports of Remote Desktop Manager |
| `src-tauri/src/store.rs` | Atomic JSON files with a `.bak` of the previous version |
| `src-tauri/src/shared/`, `src/SharedDialogs.tsx` | Shared folders: encryption, merging, and reading and replacing the file |
| `src-tauri/src/web_proxy.rs` | The way through a jump host for web pages |
| `src-tauri/src/onepassword.rs` | Calls to the `op` CLI |
| `src-tauri/src/bitwarden.rs` | Calls to the `bw` CLI, and its session key |
| `src-tauri/src/ssh_agent.rs` | Lists keys in the SSH agent of 1Password or Bitwarden and signs in with them |
| `src-tauri/src/web.rs`, `src/WebPage.tsx` | Web pages, and filling in sign-ins |
| `src-tauri/src/session/manage/`, `src/ManagePanel.tsx` | PowerShell, Windows services, Hyper-V and event logs (`src/EventsPanel.tsx`). The `.ps1` files are built into the app |
| `src-tauri/src/trust.rs` | Remembered SSH host keys, and RDP and VNC certificates |
| `src-tauri/src/folders.rs`, `src/FoldersDialog.tsx` | Which local folders each RDP server gets |
| `src-tauri/src/session/` | One module per protocol, plus jump hosts, tunnels, reconnecting, files over SFTP and the clipboard (`clipboard_files.rs` for files over RDP). For RDP also `gateway.rs`, `monitors.rs`, `sound.rs` (played by `src/speaker.ts`) and `drive.rs`, which keeps servers inside the folders they were given. Each session runs on its own thread |

Connections are saved in the system's app config folder (`%APPDATA%\app.gangwayremote.desktop` on Windows). The app used to be called Session Manager: on its first start it copies connections and trusted servers from that version's folder, and leaves the originals there. Set `GANGWAY_DATA_DIR` to use another folder, for example when testing.

The icon's drawings are in `src-tauri/icons/source`: a detailed one, and simpler ones for small sizes. `icon.ico` came with the logo, and has the detailed one from 48 pixels up and the simpler ones below, so don't replace it with the output of `tauri icon`, which only shrinks one.

## Limits

- Transfers that were cut off start over; they don't resume. Permissions and owners can't be changed in the file panel.
- RDP doesn't pass on printers, smart cards, USB devices or the microphone.
- In shared local folders, Explorer on the server doesn't notice changes made here until you refresh it, and permissions can't be changed from there.
- An RD Gateway that asks for more than a password, such as a code from a phone, hasn't been tried.
- The RDP clipboard carries plain text, images and, on Windows, files, but no formatted text. Turn it off per connection for servers you don't trust: they can read whatever you copy while their desktop has the focus, including files you copied before you clicked into it.
- H.264 for RDP is decoded by Windows itself. On macOS and Linux, servers fall back to RemoteFX.
- VNC doesn't do RealVNC's or UltraVNC's own sign-in, encryption without a certificate, or resizing the server's desktop to the window. Its clipboard carries only text in Western European characters; others arrive as question marks.
- A serial line can't tell the device how large the terminal is, so full-screen programs assume 80 by 24 unless you set it there, for example with `stty rows 40 cols 120`.
- Web pages in tabs are made for Windows. On macOS and Linux they haven't been tried; Linux needs X11 and can't move them to another window.
- The app starts PowerShell with its script on the command line, which antivirus software can take for an attack. Nothing in it is hidden: signing the app is the way to earn its trust, not turning protection off.
- Telnet is unencrypted, and signs in through the terminal rather than with saved credentials.

## Roadmap

- **Web pages through jump hosts on macOS.**

## License

The source is available under the [PolyForm Noncommercial License 1.0.0](LICENSE.md): you can use, change and share Gangway Remote for noncommercial purposes. Personal use counts, and so does use by schools, charities and government. For commercial use, open an issue to ask about a license.

The libraries it uses keep their own licenses, which are installed next to the app.
