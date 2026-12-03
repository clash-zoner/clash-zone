# A VM test of `programs.clash-zone.serviceMode`: the service, who may reach
# its socket, and the path the app takes to reload a config (a 0600 file
# written by a group member, then `PUT /configs?force=true` by path).
{ self }:
{
  name = "clash-zone-service-mode";

  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.clash-zone = {
        enable = true;
        serviceMode = true;
        users = [ "alice" ];
      };
      # The TUN check below also shows what the core does to resolved as root.
      services.resolved.enable = true;
      users.users = {
        alice.isNormalUser = true;
        bob.isNormalUser = true;
      };
      environment.systemPackages = [
        pkgs.curl
        pkgs.iproute2
      ];
    };

  testScript = ''
    import json
    import shlex
    import time

    SOCKET = "/run/clash-zone/mihomo.sock"
    CONFIG_DIR = "/var/lib/clash-zone/config"
    CONFIG = f"{CONFIG_DIR}/config.yaml"

    def as_user(user, command):
        return f"runuser -u {user} -- sh -c {shlex.quote(command)}"

    def get(user, path):
        out = machine.succeed(as_user(user, f"curl --silent --fail --unix-socket {SOCKET} http://l{path}"))
        return json.loads(out)

    def reload(user, path):
        # Prints the status code after the body, the way a client sees it.
        command = (
            f"curl --silent --write-out '\\n%{{http_code}}' --request PUT --unix-socket {SOCKET} "
            f"--data {shlex.quote(json.dumps({'path': path}))} 'http://l/configs?force=true'"
        )
        body, _, code = machine.succeed(as_user(user, command)).rpartition("\n")
        return code, body

    def write_config(user, text):
        # What zone-core's write_atomic does: a 0600 staging file renamed over the target.
        staging = f"{CONFIG_DIR}/.config.yaml.tmp"
        machine.succeed(as_user(user, f"umask 077 && printf %s {shlex.quote(text)} > {staging} && mv {staging} {CONFIG}"))

    machine.wait_for_unit("clash-zone-mihomo.service")
    machine.wait_for_file(SOCKET)

    with subtest("the directories, the socket and the seed config"):
        assert machine.succeed("stat -c '%a %U:%G' /run/clash-zone").strip() == "750 root:clash-zone"
        assert machine.succeed(f"stat -c '%a %U:%G' {CONFIG_DIR}").strip() == "2770 root:clash-zone"
        # mihomo makes the socket world-writable; the directory above is the access control.
        assert machine.succeed(f"stat -c %a {SOCKET}").strip() == "666"
        machine.succeed(f"grep -qx 'mode: direct' {CONFIG}")

    with subtest("a group member reaches the controller, an outsider does not"):
        assert "version" in get("alice", "/version")
        machine.fail(as_user("bob", f"curl --silent --fail --unix-socket {SOCKET} http://l/version"))
        machine.fail(as_user("bob", "test -x /run/clash-zone"))
        machine.fail(as_user("bob", f"touch {CONFIG_DIR}/outsider"))

    with subtest("a member's 0600 config is reloaded by path"):
        assert get("alice", "/configs")["mode"] == "direct"
        write_config("alice", "mode: global\nlog-level: info\n")
        assert machine.succeed(f"stat -c '%a %U' {CONFIG}").strip() == "600 alice"
        code, body = reload("alice", CONFIG)
        assert code == "204", f"reload answered {code}: {body}"
        assert get("alice", "/configs")["mode"] == "global"

    with subtest("a path outside the config directory is refused"):
        code, body = reload("alice", "/etc/passwd")
        assert code != "204" and "SAFE_PATHS" in body, f"reload answered {code}: {body}"

    with subtest("the config survives a restart and the seed does not replace it"):
        machine.systemctl("restart clash-zone-mihomo.service")
        machine.wait_for_file(SOCKET)
        machine.wait_until_succeeds(as_user("alice", f"curl --silent --fail --unix-socket {SOCKET} http://l/version"))
        assert get("alice", "/configs")["mode"] == "global"

    with subtest("the sandbox still lets mihomo open a TUN device and route to it"):
        write_config(
            "alice",
            "mode: direct\nlog-level: info\n"
            "tun:\n  enable: true\n  stack: system\n  device: czone0\n"
            "  auto-route: true\n  auto-detect-interface: false\n",
        )
        code, body = reload("alice", CONFIG)
        assert code == "204", f"reload answered {code}: {body}"
        machine.wait_until_succeeds("ip link show czone0")
        machine.succeed("ip route show table 2022 | grep -q czone0")
        # As root the core needs no polkit rule to point systemd-resolved at the device;
        # its calls are made in the background, a moment after the device appears.
        for _ in range(30):
            status = machine.succeed("resolvectl status czone0")
            if "198.18.0.2" in status:
                break
            time.sleep(1)
        machine.log(status)
        assert "198.18.0.2" in status and "Default Route: yes" in status, status
  '';
}
