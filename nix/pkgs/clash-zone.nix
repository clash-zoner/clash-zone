{
  lib,
  stdenv,
  rustPlatform,
  makeWrapper,
  pkg-config,
  aws-lc,
  cacert,
  fontconfig,
  freetype,
  libxkbcommon,
  libxcb,
  wayland,
  vulkan-loader,
  libGL,
  glib,
  gsettings-desktop-schemas,
  mihomo,
  desktop-file-utils,
  librsvg,
  libicns,
  libplist,
  kdePackages,
  dbus,
  # Put KDE's config tools on the wrapper's PATH, for a Plasma session that
  # lacks them. Off by default: see postFixup.
  withKdeTools ? false,
}:

let
  inherit (stdenv.hostPlatform) isLinux isDarwin;
  appId = "io.github.clash_zoner.ClashZone";
  # The workspace version is the only one; the package follows it.
  version = (lib.importTOML ../../Cargo.toml).workspace.package.version;
  # Where GLib looks for the GNOME proxy schema (`org.gnome.system.proxy`).
  gsettingsSchemas = "${gsettings-desktop-schemas}/share/gsettings-schemas/${gsettings-desktop-schemas.name}";
  # Both platforms run the app through a wrapper that points it at the packaged
  # core: mihomo's own store path on Linux, the bundle's copy on macOS.
  # `--set-default` leaves a `CLASH_ZONE_MIHOMO` the user exported alone.
  coreWrapperArgs = core: "--set-default CLASH_ZONE_MIHOMO ${core}";
  # The directory the macOS bundle is assembled in.
  contents = "$out/Applications/ClashZone.app/Contents";
in
rustPlatform.buildRustPackage {
  pname = "clash-zone";
  inherit version;

  src = lib.cleanSourceWith {
    src = ../../.;
    filter =
      path: type:
      let
        relative = lib.removePrefix "${toString ../../.}/" (toString path);
      in
      !(builtins.elem relative [
        "target"
        "result"
        "spikes"
        ".claude"
        "clash-verge-rev"
        # The packaging itself is not an input of the build: editing it must not
        # recompile the workspace and rerun its tests.
        "nix"
        "flake.nix"
        "flake.lock"
      ])
      && lib.cleanSourceFilter path type;
  };
  cargoLock.lockFile = ../../Cargo.lock;
  cargoBuildFlags = [
    "-p"
    "clash-zone"
  ];
  cargoTestFlags = [ "--workspace" ];
  # The tests build as they do in development. In the release profile every
  # test binary would be linked with fat LTO, one at a time.
  checkType = "debug";
  # nixpkgs overrides the profile's `strip = "symbols"` and leaves stripping to
  # stdenv, which only strips debug info: the symbol table stayed, 9.5 MB.
  stripAllList = lib.optionals isLinux [ "bin" ];

  nativeBuildInputs = [
    makeWrapper
    pkg-config
  ]
  # Render the app icon from the SVG the Linux desktop entry already ships.
  ++ lib.optionals isDarwin [
    librsvg
    libicns
  ];

  buildInputs = [
    # nixpkgs' cargo hook points rustls' aws-lc-sys at a system AWS-LC (found
    # through pkg-config) instead of letting it build its own copy.
    aws-lc
  ]
  # The GPUI front end links X11/freetype directly on Linux; on macOS it links
  # the system frameworks through the SDK and needs nothing here.
  ++ lib.optionals isLinux [
    fontconfig
    freetype
    libxkbcommon
    libxcb
  ];

  # The tests that drive a real core read MIHOMO_BIN (they skip without it), and
  # the GNOME system-proxy test needs a real `gsettings` that can see the schema.
  # mihomo is also on PATH, as in the devshell: attaching to a core, the app
  # validates a config with the mihomo it finds there, and the attach tests
  # expect that check. reqwest loads the system trust store even for a
  # unix-socket client, and the build sandbox has none.
  nativeCheckInputs = [
    glib.bin
    mihomo
  ];
  env = {
    MIHOMO_BIN = "${mihomo}/bin/mihomo";
    SSL_CERT_FILE = "${cacert}/etc/ssl/certs/ca-bundle.crt";
  }
  // lib.optionalAttrs isLinux {
    GSETTINGS_SCHEMA_DIR = "${gsettingsSchemas}/glib-2.0/schemas";
  };

  nativeInstallCheckInputs =
    lib.optionals isLinux [ desktop-file-utils ] ++ lib.optionals isDarwin [ libplist ];

  postInstall =
    lib.optionalString isLinux ''
      install -Dm644 data/${appId}.desktop -t $out/share/applications
      install -Dm644 data/${appId}.svg -t $out/share/icons/hicolor/scalable/apps
    ''
    # UNTESTED: this branch cannot be built on the machine it was written on.
    # The real executable moves into the .app and
    # bin/clash-zone becomes a symlink into it. The core is copied in beside
    # it, so the bundle carries its own mihomo. A Finder launch has no shell
    # environment, so postFixup wraps the bundle's executable to hand the app
    # that copy.
    + lib.optionalString isDarwin ''
      install -Dm644 data/Info.plist -t ${contents}
      substituteInPlace ${contents}/Info.plist \
        --replace-fail "@version@" "$version" \
        --replace-fail "@minimumSystemVersion@" "${stdenv.hostPlatform.darwinMinVersion}"

      mkdir -p ${contents}/MacOS ${contents}/Resources
      mv $out/bin/clash-zone ${contents}/MacOS/clash-zone
      install -m755 ${mihomo}/bin/mihomo ${contents}/MacOS/mihomo

      # png2icns accepts only the sizes icns has a slot for; 64 is not one.
      iconset=$(mktemp -d)
      for size in 16 32 48 128 256 512 1024; do
        rsvg-convert --width $size --height $size \
          data/${appId}.svg --output $iconset/$size.png
      done
      png2icns ${contents}/Resources/ClashZone.icns $iconset/*.png
    '';

  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    $out/bin/clash-zone --help >/dev/null
  ''
  + lib.optionalString isLinux ''
    entry=$out/share/applications/${appId}.desktop
    desktop-file-validate "$entry"
    grep -qx "Exec=clash-zone %u" "$entry"
    test -s $out/share/icons/hicolor/scalable/apps/${appId}.svg
    # The wrapper must hand the app the packaged core and the GNOME schemas.
    grep -q "CLASH_ZONE_MIHOMO.*${mihomo}/bin/mihomo" $out/bin/clash-zone
    grep -q "${gsettingsSchemas}" $out/bin/clash-zone
  ''
  + lib.optionalString isDarwin ''
    test -x ${contents}/MacOS/clash-zone
    test "$(realpath $out/bin/clash-zone)" = "$(realpath ${contents}/MacOS/clash-zone)"
    # The bundle's own core runs, and the wrapper hands the app that copy.
    ${contents}/MacOS/mihomo -v >/dev/null
    grep -q "CLASH_ZONE_MIHOMO.*${contents}/MacOS/mihomo" ${contents}/MacOS/clash-zone
    plistutil --infile ${contents}/Info.plist --outfile /dev/null
    ! grep -q '@[A-Za-z]*@' ${contents}/Info.plist
    grep -q "<string>clash</string>" ${contents}/Info.plist
    test -s ${contents}/Resources/ClashZone.icns
  ''
  + ''
    runHook postInstallCheck
  '';

  # `gsettings` (glib.bin) and the GNOME schemas make the GNOME system-proxy
  # backend work on Nix. KDE's `kreadconfig6`/`kwriteconfig6` and `dbus-send`
  # are not wrapped in by default: a KDE session ships them, matched to its
  # own Plasma version (NixOS's Plasma 6 module installs `kconfig`), and
  # wrapping `kdePackages.kconfig` would add its 671 MiB Qt closure to every
  # install, GNOME ones included. `withKdeTools` appends them to PATH, so a
  # session's own copies still win.
  postFixup =
    lib.optionalString isLinux ''
      wrapProgram $out/bin/clash-zone \
        ${coreWrapperArgs "${mihomo}/bin/mihomo"} \
        --prefix PATH : ${lib.makeBinPath [ glib.bin ]} \
        ${lib.optionalString withKdeTools "--suffix PATH : ${
          lib.makeBinPath [
            kdePackages.kconfig
            dbus
          ]
        }"} \
        --prefix XDG_DATA_DIRS : ${gsettingsSchemas} \
        --prefix LD_LIBRARY_PATH : ${
          lib.makeLibraryPath [
            wayland
            vulkan-loader
            libGL
          ]
        }
    ''
    # UNTESTED, like the bundle itself. macOS has `networksetup` on the system PATH.
    # wrapProgram turns Contents/MacOS/clash-zone into a shell script that execs
    # the real binary, now `.clash-zone-wrapped` beside it. The script names its
    # shell, the binary and the core by store path, so the bundle runs from the
    # Nix store, not as a copy outside it.
    + lib.optionalString isDarwin ''
      wrapProgram ${contents}/MacOS/clash-zone ${coreWrapperArgs "${contents}/MacOS/mihomo"}
      mkdir -p $out/bin
      ln -s ${contents}/MacOS/clash-zone $out/bin/clash-zone
    '';

  passthru = {
    # The module installs this same core as the TUN capability wrapper and
    # the system service, so the app and the core it launches cannot diverge.
    inherit mihomo;
  };

  meta = {
    description = "A native desktop client for the mihomo proxy core";
    homepage = "https://github.com/clash-zoner/clash-zone";
    mainProgram = "clash-zone";
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  };
}
