# A VM test of `programs.clash-zone.tunMode` next to systemd-resolved: an
# unprivileged user's mihomo, started through the capability wrapper, opens a
# TUN device, and what it takes for it to point resolved at that device.
{ self }:
{
  name = "clash-zone-tun-mode";

  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.clash-zone = {
        enable = true;
        tunMode = true;
      };
      services.resolved.enable = true;
      security.polkit.enable = true;
      users.users.alice.isNormalUser = true;
      environment.systemPackages = [
        pkgs.libcap
        pkgs.iproute2
        pkgs.curl
        pkgs.jq
      ];
    };

  testScript = ''
    import shlex
    import time

    WRAPPER = "/run/wrappers/bin/clash-zone-mihomo"
    HOME = "/home/alice/core"

    def as_alice(command):
        return f"runuser -u alice -- sh -c {shlex.quote(command)}"

    machine.wait_for_unit("systemd-resolved.service")
    machine.wait_for_unit("polkit.service")

    with subtest("the wrapper carries the capabilities"):
        caps = machine.succeed(f"getcap $(readlink -f {WRAPPER})")
        for cap in ["cap_net_admin", "cap_net_bind_service", "cap_net_raw"]:
            assert cap in caps, caps

    with subtest("an unprivileged user's core opens a TUN device and routes to it"):
        config = (
            "mode: direct\nlog-level: debug\n"
            "tun:\n  enable: true\n  stack: system\n  device: czone0\n"
            "  auto-route: true\n  auto-detect-interface: false\n"
        )
        machine.succeed(as_alice(f"mkdir -p {HOME} && printf %s {shlex.quote(config)} > {HOME}/config.yaml"))
        # The app starts the core from the user's session, which has the system PATH.
        machine.succeed(
            "systemd-run --unit=alice-core --uid=alice --setenv=PATH=/run/current-system/sw/bin "
            f"-- {WRAPPER} -d {HOME} -f {HOME}/config.yaml -ext-ctl-unix {HOME}/ctl.sock"
        )
        machine.wait_until_succeeds("ip link show czone0")
        machine.succeed("ip route show table 2022 | grep -q czone0")

    with subtest("without a polkit rule resolved ignores the TUN device"):
        # sing-tun runs these three `resolvectl` calls and discards their errors.
        for call in ["domain czone0 '~.'", "default-route czone0 true", "dns czone0 198.18.0.2"]:
            out = machine.fail(as_alice(f"resolvectl {call} 2>&1"))
            machine.log(f"resolvectl {call}: {out.strip()}")
        # The core's own calls are made in the background; give them time to land, and to be refused.
        time.sleep(3)
        status = machine.succeed("resolvectl status czone0")
        machine.log(status)
        assert "198.18.0.2" not in status and "Default Route: yes" not in status, status

    with subtest("a polkit rule for alice lets the core configure resolved"):
        machine.succeed(
            "cat > /etc/polkit-1/rules.d/50-clash-zone.rules <<'EOF'\n"
            "polkit.addRule(function (action, subject) {\n"
            "  var allowed = [\n"
            "    'org.freedesktop.resolve1.set-dns-servers',\n"
            "    'org.freedesktop.resolve1.set-domains',\n"
            "    'org.freedesktop.resolve1.set-default-route',\n"
            "    'org.freedesktop.resolve1.revert',\n"
            "  ];\n"
            "  if (subject.user == 'alice' && allowed.indexOf(action.id) >= 0) {\n"
            "    return polkit.Result.YES;\n"
            "  }\n"
            "});\n"
            "EOF"
        )
        machine.succeed("systemctl restart polkit.service")
        machine.succeed("systemctl stop alice-core.service")
        machine.wait_until_fails("ip link show czone0")
        since = machine.succeed("date +%s").strip()
        machine.succeed(
            "systemd-run --unit=alice-core2 --uid=alice --setenv=PATH=/run/current-system/sw/bin "
            f"-- {WRAPPER} -d {HOME} -f {HOME}/config.yaml -ext-ctl-unix {HOME}/ctl2.sock"
        )
        machine.wait_until_succeeds("ip link show czone0")
        # sing-tun makes its resolvectl calls once, in the background, a moment after the device
        # appears. What the rule decides is whether resolved takes them, which its journal records.
        # The link's final state is not asserted: under load, resolved can take the settings and
        # then reset them while it sets up the new link, and sing-tun does not set them again.
        for setting in [
            "set search domain list to: ~.",
            "set default route setting: yes",
            "set DNS server list to: 198.18.0.2",
        ]:
            machine.wait_until_succeeds(
                f"journalctl -u systemd-resolved --since @{since} | grep -q 'czone0: Bus client {setting}'",
                timeout=60,
            )
        machine.log(machine.succeed("resolvectl status czone0"))

    with subtest("the app's own core opens TUN through the wrapper, started with a private umask"):
        # The cores above run the wrapper directly; the app finds the wrapper itself and starts it
        # through `sh -c 'umask 077; exec "$0" "$@"'`, which must keep its capabilities.
        machine.succeed("systemctl stop alice-core2.service")
        machine.wait_until_fails("ip link show czone0")
        app_home = "/home/alice/app"
        socket = f"{app_home}/core/mihomo.sock"
        settings = "[core]\nmixed-port = 17890\nunlock-port = 17889\n\n[core.tun]\nenable = true\n"
        machine.succeed(as_alice(f"mkdir -p {app_home} && printf %s {shlex.quote(settings)} > {app_home}/settings.toml"))
        machine.succeed(
            "systemd-run --unit=alice-app --uid=alice --setenv=PATH=/run/current-system/sw/bin "
            f"-- clash-zone --headless --no-desktop --home {app_home}"
        )
        # mihomo reports TUN enabled only once it opened the device.
        machine.wait_until_succeeds(
            as_alice(f"curl -sf --unix-socket {socket} http://core/configs | jq -e '.tun.enable == true'")
        )
        machine.succeed("ip route show table 2022 | grep -q dev")
        modes = machine.succeed(f"stat -c '%a %n' {app_home}/core {app_home}/core/cache.db")
        machine.log(modes)
        assert modes.split()[0] == "700" and modes.split()[2] == "600", modes
        machine.succeed("systemctl stop alice-app.service")
        machine.wait_until_fails("pgrep -u alice mihomo")
        machine.wait_until_fails("ip route show table 2022 | grep -q dev")
  '';
}
