self: {
  config,
  lib,
  pkgs,
  ...
}:
with lib; let
  system = "x86_64-linux";
  bin-default = self.packages.${system}.myousync;
  ui-default = self.packages.${system}.myousync-ui;
  yt-dlp = lib.getExe pkgs.yt-dlp;
  cfg = config.services.myousync;
  settingsFormat = pkgs.formats.toml {};
  configOptions =
    lib.recursiveUpdate
    (
      lib.filterAttrsRecursive (n: v: v != null) {
        scrape =
          cfg.scrape
          // {
            yt_dlp = yt-dlp;
          };
        web = {
          port = cfg.port;
          path = ui-default.outPath;
        };
        paths =
          cfg.paths
          // {
            music =
              if cfg.paths.music != null
              then cfg.paths.music
              else "${cfg.dataDir}/music";
            temp =
              if cfg.paths.temp != null
              then cfg.paths.temp
              else "${cfg.dataDir}/temp";

            file_permissions = cfg.filePermissions;
            dir_permissions = cfg.dirPermissions;
          };
        youtube = {};
        jellyfin = cfg.jellyfin;
      }
    )
    cfg.settings;
  configFile = settingsFormat.generate "myousync.toml" configOptions;
in {
  options.services.myousync = {
    enable = mkEnableOption "myousync";

    package = mkOption {
      type = types.package;
      default = bin-default;
      defaultText = literalExpression "pkgs.myousync";
      description = "myousync package to use.";
    };

    user = mkOption {
      type = types.str;
      default = "myousync";
      description = "User to run the service as.";
    };

    group = mkOption {
      type = types.str;
      default = "myousync";
      description = "Group to run the service as.";
    };

    dataDir = mkOption {
      type = types.path;
      default = "/var/lib/myousync";
      description = ''
        Base data directory,
      '';
    };

    port = mkOption {
      type = types.port;
      description = "The port to listen on.";
      default = 3001;
    };

    openFirewall = mkOption {
      type = types.bool;
      default = false;
      description = ''
      '';
    };

    environmentFile = lib.mkOption {
      type = types.nullOr types.path;
      default = null;
      example = "/run/secrets/myousync";
      description = ''
        To set the youtube auth data, point `environmentFile` at a file containing:
        ```
        MYOUSYNC__YOUTUBE__CLIENT_ID=your_id
        MYOUSYNC__YOUTUBE__CLIENT_SECRET=your_secret
        ```
      '';
    };

    settings = lib.mkOption {
      type = types.attrs;
      default = {};
      description = ''
        The root myousync.toml configuration. Nix specific config will overwrite values in this.
      '';
    };

    paths = mkOption {
      type = types.submodule {
        freeformType = settingsFormat.type;
        options.music = mkOption {
          type = types.nullOr types.path;
          description = "The folder where the final tagged files will be stored";
          default = null;
        };
        options.temp = mkOption {
          type = types.nullOr types.path;
          description = "The folder where songs will be downloaded to and held until tagged.";
          default = null;
        };
        options.migrate = mkOption {
          type = types.nullOr types.path;
          description = "An additional folder searched for already downloaded songs (matched by their `youtube_id` tag), e.g. an older library.";
          default = null;
        };
      };
      default = {};
      description = ''
        Paths used by myousync
      '';
    };

    scrape = mkOption {
      type = types.submodule {
        freeformType = settingsFormat.type;
        options.yt_dlp_rate = mkOption {
          type = types.nullOr types.str;
          default = null;
          example = "10s";
          description = "Minimum wait between yt-dlp downloads. Default `10s`.";
        };
        options.cleanup_tag_rate = mkOption {
          type = types.nullOr types.str;
          default = null;
          example = "1h";
          description = "Interval for retrying unprocessed songs. Default `1h`.";
        };
        options.playlist_sync_rate = mkOption {
          type = types.nullOr types.str;
          default = null;
          example = "5m";
          description = "Interval for fetching the YouTube playlists. Default `5m`.";
        };
        options.jellyfin_sync_rate = mkOption {
          type = types.nullOr types.str;
          default = null;
          example = "10m";
          description = "Interval for syncing playlists to Jellyfin. Default `10m`.";
        };
      };
      default = {};
      description = ''
        Sync intervals. Values are durations like `30s`, `5m` or `1h`.
        Playlists themselves are managed in the web ui.
      '';
    };

    filePermissions = mkOption {
      type = types.nullOr types.str;
      default = null;
      example = "664";
      description = ''
        Unix Permissions in octal for the music files.
      '';
    };

    dirPermissions = mkOption {
      type = types.nullOr types.str;
      default = null;
      example = "0775";
      description = ''
        Unix Permissions in octal for the artist/album folders the music files will be placed in.
      '';
    };

    jellyfin = mkOption {
      type = types.nullOr (types.submodule {
        freeformType = settingsFormat.type;
        options.server = mkOption {
          type = types.str;
          description = "Server url of the Jellyfin instance";
          example = "http://localhost:8096";
        };
        options.user = mkOption {
          type = types.str;
          description = ''
            The user to login as.
            For the password, point `environmentFile` at a file containing:
            ```
            MYOUSYNC__JELLYFIN__PASSWORD=your_password
            ```
          '';
        };
        options.collection = mkOption {
          type = types.str;
          description = "The music or parent collection to search for added audio files";
        };
        options.rewrite_path = mkOption {
          type = types.nullOr (types.submodule {
            options.from = mkOption {
              type = types.str;
              description = "Path prefix as seen by myousync.";
              example = "/var/lib/myousync/music/";
            };
            options.to = mkOption {
              type = types.str;
              description = "The same path prefix as seen by Jellyfin.";
              example = "/media/music/";
            };
          });
          default = null;
          description = ''
            Rewrites local file paths to the paths Jellyfin sees,
            needed when Jellyfin mounts the music folder at a different location.
          '';
        };
      });
      default = null;
      description = ''
        Syncronization to jellyfin
      '';
    };
  };

  config = mkIf cfg.enable {
    environment.systemPackages = [cfg.package];

    systemd.services.myousync = {
      description = "myousync music syncronization service";
      after = ["network-online.target"];
      wants = ["network-online.target"];
      wantedBy = ["multi-user.target"];
      restartTriggers = [configFile];

      environment = {
        RUST_BACKTRACE = "1"; # TODO remove
      };

      serviceConfig = {
        Type = "simple";
        User = cfg.user;
        Group = cfg.group;
        WorkingDirectory = cfg.dataDir;
        # ExecStart = "${getExe cfg.package}";
        ExecStart = "${getExe cfg.package} run ${configFile}";
        Restart = "on-failure";
        TimeoutSec = 15;
        EnvironmentFile = lib.mkIf (cfg.environmentFile != null) cfg.environmentFile;
      };
    };

    users.users = mkIf (cfg.user == "myousync") {
      myousync = {
        inherit (cfg) group;
        isSystemUser = true;
        home = cfg.dataDir;
        createHome = true;
      };
    };

    users.groups = mkIf (cfg.group == "myousync") {
      myousync = {};
    };

    networking.firewall = mkIf cfg.openFirewall {
      allowedTCPPorts = [
        cfg.port
      ];
    };
  };
}
