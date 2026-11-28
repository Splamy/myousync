# myousync

Syncs YouTube playlists to a local, tagged music library and optionally mirrors them as playlists to Jellyfin.

- Downloads every video of the configured YouTube playlists with `yt-dlp`.
- Tags them via MusicBrainz and sorts them into `artist/album` folders.
- Mirrors each playlist to a Jellyfin playlist. YouTube is the source of truth: songs added to the Jellyfin playlist by hand are removed on the next sync.
- Web UI to fix tags, retry downloads, and manage playlists and their sync status.

## Configuration (`myousync.toml`)

The config file is read from the `run <path>` argument, then from `$MYOUSYNC_CONFIG_FILE`, then from `./myousync.toml`.  
Every value can also be set as an environment variable `MYOUSYNC__<SECTION>__<KEY>`, for example `MYOUSYNC__JELLYFIN__PASSWORD`. Use this for secrets.

```toml
[paths]
music = "/srv/music"              # final tagged library
temp = "/var/lib/myousync/temp"   # downloads waiting to be tagged
# migrate = "/srv/old-music"      # optional: existing songs found here (by youtube_id tag) are not downloaded again
# file_permissions = "664"        # optional, octal
# dir_permissions = "775"         # optional, octal

[youtube]
client_id = "..."                 # Google OAuth client of type "TVs and Limited Input devices"
client_secret = "..."

[web]
port = 3001                       # default 3001
path = "ui/dist"                  # built web UI

[scrape]
yt_dlp = "yt-dlp"                 # path to yt-dlp, default "yt-dlp"
# Durations like "30s", "5m", "1h"
# yt_dlp_rate = "10s"             # min wait between downloads
# playlist_sync_rate = "5m"       # how often YouTube playlists are fetched
# jellyfin_sync_rate = "10m"      # how often playlists are synced to Jellyfin
# cleanup_tag_rate = "1h"         # how often unprocessed songs are retried

# Optional: playlist sync to Jellyfin
[jellyfin]
server = "http://localhost:8096"
user = "myousync"
password = "..."                  # better: MYOUSYNC__JELLYFIN__PASSWORD
collection = "<music library id>" # the id of the Jellyfin library that contains `paths.music`
# Use this if Jellyfin sees the music folder under a different path.
# rewrite_path = { from = "/srv/music/", to = "/media/music/" }
```

Playlists are not configured in the file. Add them in the web UI under **Playlists**: the YouTube playlist id, plus an optional Jellyfin playlist id to mirror it to. The Jellyfin playlist has to exist already.

## First start

1. Create a login for the web UI. The database `ytdata.db` lives in the working directory:
   ```sh
   myousync user-add <name>
   ```
   It reads the password from stdin (type it, or pipe it in). Running it again for an existing user updates the password. `myousync user-list` shows all users, `myousync user-remove <name>` deletes one, and `myousync --help` lists every command.
2. Start the server with `myousync run myousync.toml`. On the first start, the log shows a Google URL and a code. Open the URL and enter the code to grant YouTube access. You have to do this again if the token is ever revoked.
3. Open `http://localhost:3001`, log in, and add playlists.

## NixOS

```nix
# flake.nix
{
  inputs.myousync.url = "github:Splamy/myousync";

  outputs = { nixpkgs, myousync, ... }: {
    nixosConfigurations.myhost = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        myousync.nixosModules.myousync
        {
          services.myousync = {
            enable = true;
            port = 3001;
            openFirewall = false;
            # dataDir = "/var/lib/myousync";      # database, default music/ and temp/
            paths.music = "/srv/music";
            filePermissions = "664";
            dirPermissions = "775";

            scrape.playlist_sync_rate = "5m";
            scrape.jellyfin_sync_rate = "10m";

            jellyfin = {
              server = "http://localhost:8096";
              user = "myousync";
              collection = "<music library id>";
              # rewrite_path = { from = "/srv/music/"; to = "/media/music/"; };
            };

            # Secrets, one per line:
            #   MYOUSYNC__YOUTUBE__CLIENT_ID=...
            #   MYOUSYNC__YOUTUBE__CLIENT_SECRET=...
            #   MYOUSYNC__JELLYFIN__PASSWORD=...
            environmentFile = "/run/secrets/myousync";

            # Any other myousync.toml value; wins over the options above.
            # settings = { };
          };
        }
      ];
    };
  };
}
```

The module supplies `yt-dlp` and the web UI automatically. After the first deploy:

```sh
# Create a web UI user (run as the service user so the database lands in dataDir)
sudo -u myousync sh -c 'cd /var/lib/myousync && myousync user-add <name>'

# Find the YouTube authorization URL and code
journalctl -u myousync -e
```
