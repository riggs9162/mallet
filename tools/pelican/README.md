# Editing a map together

Open **File → Multiplayer**. The first editor shares a map. Everyone else joins.
Both actions open a separate, unsaved tab. The original stays open. Use the same
game content on each machine. Only the map travels over the network.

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

One running server holds one room. It keeps working when the first editor leaves.
Every accepted upload is saved to `shared.vmf` in the working directory before
confirmation. Keep this directory on persistent storage. Pelican uses the server
volume by default. After a restart, use **Join map** to resume the saved room.

### Saves and recovery

The first line of `shared.vmf` is a VMF comment containing the revision and checksum.
The server writes a temporary file and atomically replaces the previous save.
A failed write pauses sync. Save your local edits before rejoining. Only changes
that reach the server are persisted. Keep separate backups for version history.

- To back up the room, download `shared.vmf` from Pelican Files.
- To restore, stop the server, keep a copy of the current file, upload the complete
  backup as `shared.vmf` and start the server. A damaged save blocks startup.
- To share a different map, stop the server and rename the existing save to a backup.
  Start the empty room and share from Mallet. Use this method for edited VMF files too.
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
   This key grants full map access. Use a separate key for each server.
3. Upload `mallet-session` from the Linux server package to the server root.
   Start the server and look for “Mallet session listening on port” in the console.
4. Point a dedicated DNS name at the reverse proxy. Serve HTTPS with a publicly
   trusted certificate. Keep the raw allocation private. Forward GET, PUT,
   Authorization and X-Mallet-Revision without caching or redirecting.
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
   the room key in Mallet. Use **Share active map to empty server** once.
   Others use **Join map** with the same address and key. Keep panel API keys private.

For a standalone installation, build on Linux with
`cargo build --release --locked -p mallet-session` and run
`target/release/mallet-session` with SERVER_PORT and MALLET_KEY in its environment.
Use the same HTTPS proxy setup. The process listens on all IPv4 interfaces.

## Trusted LAN

Choose **Host active map**, allow the chosen TCP port on the private network,
and copy the generated room key. Others enter the host's private IPv4 address
including scheme and port, for example `http://192.168.1.25:28470`, and choose
**Join map**. LAN traffic includes the key and map in clear text. Keep this
port off the public internet. Stopping the LAN host ends the room.

## Sync and recovery

Mallet sends completed edits from the active shared tab without waiting for Save.
While you move or resize a selection or draw a block, other editors see a colored
outline. Camera updates check for new revisions about every 125 ms, with a separate
750 ms check if camera updates are delayed. Incoming edits wait while you drag or
type. Switching tabs pauses sync. Each edit batch uploads a complete
UTF-8 VMF, limited to 16 MiB and 256 faces per brush. The remote version replaces
local undo history. Save locally to keep an independent copy.

If two people edit from the same revision, the server accepts the first upload.
The other editor pauses with their changes intact. Choose **Rejoin in new tab**
and copy the desired edits from the old tab into the latest version. There is no
automatic merge. After a connection failure, check the latest version before
repeating work. Disconnecting leaves your local tab open.
