{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.clash-zone;

  group = "clash-zone";
  stateDir = "/var/lib/clash-zone";
  configDir = "${stateDir}/config";
  socket = "/run/clash-zone/mihomo.sock";

  # The core the package was built with, so the app and the core it launches
  # (or attaches to) are one version.
  mihomo = cfg.package.mihomo or pkgs.mihomo;

  # Written only when absent: the app replaces the file, and a rebuild must not
  # put the seed back over a profile the user switched to.
  seedConfig = pkgs.writeShellApplication {
    name = "clash-zone-seed-config";
    runtimeInputs = [ pkgs.coreutils ];
    text = ''
      file=${configDir}/config.yaml
      if [ ! -e "$file" ]; then
        install -m 0660 /dev/stdin "$file" <<'YAML'
      # Seeded by the clash-zone NixOS module; the app replaces this file.
      mode: direct
      log-level: info
      YAML
      fi
    '';
  };
in
{
  options.programs.clash-zone = {
    enable = lib.mkEnableOption "clash-zone, a native desktop client for the mihomo proxy core";

    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ../pkgs/clash-zone.nix { };
      defaultText = lib.literalExpression "clash-zone.packages.\${system}.clash-zone";
      description = ''
        The clash-zone package. Its `mihomo` attribute is also the core that
        {option}`programs.clash-zone.tunMode` and {option}`programs.clash-zone.serviceMode` run, so override it with
        `package.override { mihomo = ...; }`.

        The flake's NixOS module defaults this to the flake's own package.
      '';
    };

    tunMode = lib.mkEnableOption "TUN mode for the app's own core" // {
      description = ''
        Let the app's own mihomo create a TUN device without running as root.

        This installs {file}`/run/wrappers/bin/clash-zone-mihomo`, a copy of
        mihomo with `cap_net_admin,cap_net_bind_service,cap_net_raw` file
        capabilities. The app prefers it over the packaged core on its own, so
        nothing needs configuring in the app.

        The wrapper is executable by every local user, and a mihomo that holds
        `CAP_NET_ADMIN` can reconfigure the machine's network. Enable this only
        on a machine whose users you trust with that. {option}`programs.clash-zone.serviceMode` keeps
        the privilege behind a group instead.

        ### With systemd-resolved

        With `auto-route` on (the app's default) mihomo's TUN code runs
        `resolvectl domain`, `default-route` and `dns` on the new device, and
        `revert` when it closes, so that resolved sends queries to the TUN's DNS
        server. It ignores their errors. Those calls are guarded by polkit, the
        capabilities above do not include `CAP_SYS_ADMIN`, which would skip
        polkit, and the default policy asks an administrator to authenticate.
        Nothing can answer that prompt, so the calls are refused: the device and
        its routes still come up, but resolved never learns about the TUN's DNS
        server. Nothing is logged by mihomo.

        With the app's default `dns-hijack` of `any:53`, DNS traffic that reaches
        the TUN is still answered by mihomo. If you want resolved pointed at the
        TUN as well, allow the four actions for your user:

        ```nix
        security.polkit.extraConfig = '''
          polkit.addRule(function (action, subject) {
            var allowed = [
              "org.freedesktop.resolve1.set-dns-servers",
              "org.freedesktop.resolve1.set-domains",
              "org.freedesktop.resolve1.set-default-route",
              "org.freedesktop.resolve1.revert",
            ];
            if (subject.user == "alice" && allowed.indexOf(action.id) >= 0) {
              return polkit.Result.YES;
            }
          });
        ''';
        ```

        That lets every process of that user change the system's DNS settings, so
        the module does not add it for you. The service mode runs as root and
        needs none of this.
      '';
    };

    serviceMode = lib.mkEnableOption "the clash-zone-mihomo system service" // {
      description = ''
        Run mihomo as a system service, `clash-zone-mihomo`, that the app
        attaches to instead of starting a core of its own. The core is
        privileged, so TUN works, and the app stays unprivileged.

        The service runs as root in a hardened sandbox with only `CAP_NET_ADMIN`,
        `CAP_NET_RAW` and `CAP_NET_BIND_SERVICE`, plus `CAP_DAC_READ_SEARCH` so it
        can also read a config file only its writer may read, as earlier versions
        of the app wrote them. Its controller is a unix
        socket in {file}`/run/clash-zone`, a directory only the `clash-zone`
        group can enter: mihomo makes the socket itself world-writable, so the
        directory is the access control. Add the people who may control the core
        to {option}`programs.clash-zone.users`.

        Configs reach the core through {file}`/var/lib/clash-zone/config`, which
        the `clash-zone` group can write. The service reads
        {file}`config.yaml` there, and mihomo accepts a reload by path only for
        paths under that directory. The app writes that file readable by the
        group, which the setgid directory gives it: before handing the core a
        config, the app reads the one there, written by any member, to put it
        back if the new one fails.

        The app attaches to the service by itself when its {file}`settings.toml`
        (by default {file}`~/.local/share/io.github.clash_zoner.ClashZone/settings.toml`)
        names no core source and the user may use the socket and the config
        directory. A source chosen in the app is kept. Choosing the service by
        hand looks like this:

        ```toml
        [core.source]
        kind = "attach"
        endpoint = { kind = "unix", path = "/run/clash-zone/mihomo.sock" }
        delivery = { kind = "shared-dir", path = "/var/lib/clash-zone/config" }
        ```
      '';
    };

    users = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "alice" ];
      description = ''
        Users added to the `clash-zone` group, which may talk to the service's
        controller socket and write its config directory. They can make the
        core, which runs as root, load any config, so treat membership as
        a privilege. Only used by {option}`programs.clash-zone.serviceMode`; log in again for a new
        membership to take effect.
      '';
    };
  };

  # There is deliberately no `autoStart` option: the app writes and removes its
  # own per-user XDG autostart entry from its settings, and a system-wide entry
  # in /etc/xdg/autostart would start it for every user with no switch in the
  # app to turn it off.

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      { environment.systemPackages = [ cfg.package ]; }

      (lib.mkIf (cfg.tunMode || cfg.serviceMode) {
        # /dev/net/tun only exists once the module is loaded.
        boot.kernelModules = [ "tun" ];
      })

      (lib.mkIf cfg.tunMode {
        security.wrappers.clash-zone-mihomo = {
          source = "${mihomo}/bin/mihomo";
          capabilities = "cap_net_admin,cap_net_bind_service,cap_net_raw+ep";
          owner = "root";
          group = "root";
        };
      })

      (lib.mkIf cfg.serviceMode {
        warnings = lib.optional (cfg.users == [ ]) ''
          programs.clash-zone.serviceMode is on but programs.clash-zone.users is empty, so
          nobody can reach the clash-zone-mihomo controller socket.
        '';

        users.groups.${group}.members = cfg.users;

        # The setgid bit keeps every file the app writes here in the group, which
        # may read it (0640): the next member to deliver a config reads it first.
        systemd.tmpfiles.rules = [ "d ${configDir} 2770 root ${group} -" ];

        systemd.services.clash-zone-mihomo = {
          description = "mihomo core for clash-zone";
          wantedBy = [ "multi-user.target" ];
          wants = [ "network-online.target" ];
          after = [ "network-online.target" ];
          # mihomo refuses to reload a config outside its home and these paths.
          environment.SAFE_PATHS = configDir;
          serviceConfig = {
            ExecStartPre = lib.getExe seedConfig;
            ExecStart = "${mihomo}/bin/mihomo -d ${stateDir} -f ${configDir}/config.yaml -ext-ctl-unix ${socket}";
            Restart = "on-failure";
            RestartSec = 3;

            Group = group;
            StateDirectory = "clash-zone";
            StateDirectoryMode = "0755";
            # root:clash-zone, so only the group reaches the world-writable socket inside.
            RuntimeDirectory = "clash-zone";
            RuntimeDirectoryMode = "0750";
            UMask = "0027";

            CapabilityBoundingSet = [
              "CAP_NET_ADMIN"
              "CAP_NET_RAW"
              "CAP_NET_BIND_SERVICE"
              # The app writes config.yaml readable by this service's group. One
              # only its writer may read, as earlier versions of the app wrote it,
              # root without this reads only as its mode allows, so a reload by
              # path fails with "permission denied". This is the read-only bypass,
              # narrower than CAP_DAC_OVERRIDE.
              "CAP_DAC_READ_SEARCH"
            ];
            NoNewPrivileges = true;
            ProtectSystem = "strict";
            ReadWritePaths = [ stateDir ];
            ProtectHome = true;
            PrivateTmp = true;
            ProtectKernelModules = true;
            ProtectKernelLogs = true;
            ProtectControlGroups = true;
            ProtectClock = true;
            ProtectHostname = true;
            RestrictNamespaces = true;
            RestrictRealtime = true;
            RestrictSUIDSGID = true;
            LockPersonality = true;
            SystemCallArchitectures = "native";
            # TUN needs netlink and packet sockets; /dev/net/tun is the one device it opens.
            RestrictAddressFamilies = [
              "AF_INET"
              "AF_INET6"
              "AF_UNIX"
              "AF_NETLINK"
              "AF_PACKET"
            ];
            DevicePolicy = "closed";
            DeviceAllow = [ "/dev/net/tun rw" ];
          };
        };
      })
    ]
  );
}
