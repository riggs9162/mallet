# Editing a map together

Open **File → Multiplayer**, enter the server address and room key, and choose
**Connect**. Everyone with the key can list, read and edit all maps in that room.
Use the same game content on each machine.

## Private and shared rooms

A dedicated server can host two rooms at the same address. The key selects the
room. Each has independent tabs, revisions, cameras and saves.

- **Room key** (`MALLET_KEY`) opens the original room. All existing maps stay
  in the server root. Rotate this key before making the room private if anyone
  else knows it.
- **Shared room key** (`MALLET_SHARED_KEY`) opens the second room. Generate
  a different key with `openssl rand -hex 32` and give collaborators only this
  key. Saves use the same filenames under `shared/`. Include it in backups.
  Leaving the key blank disables access without deleting those saves.

Upgrade the executable and update the Pelican egg or add its optional variable,
then restart. Standalone hosts can set both environment variables directly.
To switch rooms, disconnect all tabs and enter the other key. Mallet remembers
one key per address. Clear **Remember this session** for a temporary visit.

## Working with shared tabs

- Choose **Join** beside a map, or type a unique name and choose **Share as new tab**
  to publish a copy of the active map. Names use 1–32 letters, digits, hyphens or
  underscores. Mallet converts letters to lowercase. Each room holds up to 12 maps.
- Choose **Refresh tabs** to see maps added by other editors. Click an open map’s
  name in Multiplayer to switch to it. Each map has independent sync and cameras.
- Teal tabs with the group icon and **Shared** are connected. Amber **Paused** tabs
  need attention. Local tabs remain gray. A dot means there are unsaved local changes.
- Choose **Leave** to keep a local copy and stop syncing only that tab. Closing a tab
  also leaves it. The server keeps the map available for others. **Disconnect all tabs**
  ends your connection and leaves the local copies open.
- Older editors see only `main`, the original shared map. Use the updated editor and
  server for multiple maps. A single editor connects to one server at a time.

## Finding other editors

Enter a nickname before joining or change it in **File → Multiplayer**. Use up to
24 letters, numbers, spaces, dots, underscores or hyphens. Blank names appear as
Guest. Each connected camera gets a color and number, so matching names stay
distinct. The editor list shows your own color. Other editors appear as labeled
markers with direction arrows in 2D and 3D views.

The active shared tab sends camera position, direction and nickname separately
from map edits. Up to 16 cameras can be visible in a room. Inactive cameras expire
after eight seconds. Camera markers and nicknames stay out of the saved map.
Older clients can still edit, but need the updated editor to share cameras.

## Internet hosting with Pelican

The server keeps working when the first editor leaves. It saves each upload before
confirming it. The original `main` tab uses `shared.vmf`. Other tabs use
`tab-<name>.vmf` in the working directory, for example `tab-vault.vmf`. Keep this directory on persistent storage. Pelican uses the server
volume by default. After a restart, use **Join** to resume the saved room.

### Saves and recovery

The first line of each server save is a VMF comment containing the revision and checksum.
The server writes a temporary file and atomically replaces the previous save.
A failed write pauses sync. Save your local edits before rejoining. Only changes
that reach the server are persisted. Keep separate backups for version history.

- To back up a tab, download its VMF from Pelican Files.
- To restore it, stop the server, keep a copy of the current file, upload the complete
  backup under the same name and start the server. A damaged save blocks startup.
- To retire a tab, stop the server and move its save outside the server directory
  or change its extension to `.bak`. Restart the server. Keep backups outside the
  `tab-*.vmf` naming pattern. Share edited VMF files through the editor.
- To upgrade an older memory-only server, save the latest map locally first, replace
  the stopped executable and share that map once. Each standalone process needs its
  own working directory. Editor-hosted LAN rooms remain temporary.

### Installation

1. Import [the Mallet egg](egg-mallet.json) in Pelican. Create a server on an
   x86-64 Linux node with a private TCP allocation, for example 172.18.0.1 port
   28470 for a reverse proxy running on the same host. Verify the bridge address with
   `docker port <container>` and use that address below. Leave automatic startup off.
2. Generate a fresh room key with `openssl rand -hex 32`. Set it in the server's
   **Room key** variable. Share it privately with trusted collaborators only.
   This key grants full access to the original room. Set **Shared room key** for a second room.
3. Upload `mallet-session` from the Linux server package to the server root.
   Start the server and look for “Mallet session listening on port” in the console.
4. Point a dedicated DNS name at the reverse proxy. Serve HTTPS with a publicly
   trusted certificate. Keep the raw allocation private. Forward GET, PUT,
   Authorization, X-Mallet-Revision, X-Mallet-Tab and query strings without
   caching or redirecting.
   This nginx location goes inside the HTTPS server block.

```nginx
location = /mallet/v1/map {
    client_max_body_size 16m;
    proxy_request_buffering on;
    proxy_cache off;
    proxy_pass http://172.18.0.1:28470;
}

location = /mallet/v1/presence {
    client_max_body_size 1k;
    proxy_cache off;
    proxy_pass http://172.18.0.1:28470;
}
```

5. Enter the **public server address** such as `https://maps.example.org` and
   the room key in Mallet. Choose **Connect**, then **Share as new tab**.
   Others choose **Connect**, then **Join** beside the map. Keep panel API keys private.

For a standalone installation, build on Linux with
`cargo build --release --locked -p mallet-session` and run
`target/release/mallet-session` with SERVER_PORT and MALLET_KEY in its environment.
Use the same HTTPS proxy setup. The process listens on all IPv4 interfaces.

## Trusted LAN

Choose **Host active map**, allow the chosen TCP port on the private network,
and copy the generated room key. Others enter the host's private IPv4 address
including scheme and port, for example `http://192.168.1.25:28470`, and choose
**Connect**, then **Join**. The first map appears as `main`. LAN traffic includes the key and map in clear text. Keep this
port off the public internet. Stopping the LAN host ends the room.

## Sync and recovery

Mallet sends completed edits from the active shared tab without waiting for Save.
While you move or resize a selection or draw a block, other editors see a colored
outline. Camera updates check for new revisions about every 125 ms, with a separate
750 ms check if camera updates are delayed. Incoming edits wait while you drag or
type. Background tabs keep syncing about every two seconds. Only the active tab
shares your personal camera. Each edit batch uploads a complete
UTF-8 VMF, limited to 16 MiB and 256 faces per brush. The remote version replaces
local undo history. Save locally to keep an independent copy.

If two people edit from the same revision, the server accepts the first upload.
The other editor pauses with their changes intact. Choose **Rejoin in new tab**
and copy the desired edits from the old tab into the latest version. There is no
automatic merge. After a connection failure, check the latest version before
repeating work. Disconnecting leaves your local tab open.

## Returning to a session

Leave **Remember this session** checked when connecting. Mallet keeps up to eight
servers in **Recent sessions**. Choose **Reconnect**, then **Reopen previous tabs**
to join the maps again. **Disconnect** keeps the saved login. **Forget** removes
the entry and its saved key from this profile. A new LAN host generates a new key.

Mallet stores server addresses, nicknames and tab names in multiplayer.json in
your profile. Room keys go into Windows Credential Manager or the Linux desktop
keyring via secret-tool from libsecret. If the key store is unavailable, you can
still connect by entering the key manually.

Choose **Dock right** to keep Multiplayer beside the editor or **Undock** to
float it again. Each editor's camera uses their roster color. Updated guests
share their field of view and viewport proportions so their wireframes show
the shape of their view. Older guests use the viewer's lens settings.

## MCP guests

When a connected program uses its independent view on a shared map, the other
editors and the host see its camera and nickname in a separate guest color.
It follows the program's tab, even while you work on a different map. Programs
connected to the same Mallet window share one MCP view and one guest slot.

Under **Options > Automation**, change **MCP nickname** (default **Codex**) or
turn off **Show MCP as a multiplayer guest** to keep the camera local. Both
camera sharing and **Connected programs work in their own view** must be on
to publish it. The guest stops sending updates after a minute without independent
view activity. The server removes inactive cameras after eight seconds.

## Guest colors

In **Multiplayer**, click the swatch next to **Your color**. Use **Options >
Automation > MCP color** for the independent MCP guest. Changes appear live on
camera outlines, name labels, the guest list and edit previews. **Auto** restores
the color assigned to your guest slot. Each Mallet profile remembers both choices
across sessions. Two guests may choose the same color, so labels include a slot
number.

Custom colors require an updated server and updated viewers. Older clients
continue to see the automatic palette. If you run a reverse proxy, forward
the X-Mallet-Color request header on the presence route.
