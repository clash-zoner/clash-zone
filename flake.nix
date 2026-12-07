{
  description = "clash-zone: a native GPUI desktop client for mihomo";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { self, nixpkgs, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        # Intel Macs are not listed: nixpkgs 26.11 dropped x86_64-darwin and
        # refuses to evaluate it.
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (pkgs: rec {
        clash-zone = pkgs.callPackage ./nix/pkgs/clash-zone.nix { };
        default = clash-zone;
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/clash-zone";
          meta.description = "A native desktop client for the mihomo proxy core";
        };
      });

      nixosModules = rec {
        clash-zone =
          { lib, pkgs, ... }:
          {
            imports = [ ./nix/modules/clash-zone.nix ];
            # The module on its own builds the package from the user's nixpkgs;
            # through the flake it defaults to the flake's own build.
            programs.clash-zone.package =
              lib.mkDefault
                self.packages.${pkgs.stdenv.hostPlatform.system}.clash-zone;
          };
        default = clash-zone;
      };

      checks = forAllSystems (
        pkgs:
        {
          package = self.packages.${pkgs.stdenv.hostPlatform.system}.clash-zone;
        }
        # The VM tests need Linux and, to run fast, /dev/kvm on the builder.
        // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          service-mode = pkgs.testers.runNixOSTest (import ./nix/tests/service-mode.nix { inherit self; });
          tun-mode = pkgs.testers.runNixOSTest (import ./nix/tests/tun-mode.nix { inherit self; });
        }
      );

      # The Linux-only variables join mkShell's argument; merged onto the
      # shell derivation instead, they would never reach its environment.
      devShells = forAllSystems (
        pkgs:
        let
          inherit (pkgs) lib;
          linuxOnly = lib.optionals pkgs.stdenv.hostPlatform.isLinux;
        in
        {
          default = pkgs.mkShell (
            {
              packages =
                builtins.attrValues {
                  inherit (pkgs)
                    cargo
                    rustc
                    rustfmt
                    clippy
                    rust-analyzer
                    cmake
                    pkg-config
                    mihomo
                    # TLC for `cargo xtask tla`.
                    tlaplus
                    ;
                }
                # GPUI's Linux stack, the headless GUI e2e server, and the
                # gsettings keyfile backend the system-proxy tests run against.
                ++ linuxOnly (
                  builtins.attrValues {
                    inherit (pkgs)
                      gcc
                      fontconfig
                      freetype
                      libxkbcommon
                      libxcb
                      dbus
                      xvfb
                      gsettings-desktop-schemas
                      ;
                  }
                  ++ [ pkgs.glib.bin ]
                );
              RUST_SRC_PATH = pkgs.rustPlatform.rustLibSrc;
              # End-to-end tests start their own isolated core from this binary.
              MIHOMO_BIN = "${pkgs.mihomo}/bin/mihomo";
            }
            // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
              # Software Vulkan for headless GUI runs; real sessions use the system driver.
              CLASH_ZONE_E2E_VK_ICD = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.uname.processor}.json";
              # The system-proxy tests read GNOME's proxy schema from here, whatever XDG_DATA_DIRS holds.
              GSETTINGS_SCHEMA_DIR = "${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}/glib-2.0/schemas";
              LD_LIBRARY_PATH = lib.makeLibraryPath [
                pkgs.wayland
                pkgs.vulkan-loader
                pkgs.libGL
              ];
            }
          );
        }
      );

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
