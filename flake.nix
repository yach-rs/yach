{
  description = "Yach development environment";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay.url = "github:oxalica/rust-overlay";
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
      rust-overlay,
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
          config = {
            allowUnfree = true;
          };
        };

        isLinux = pkgs.stdenv.hostPlatform.isLinux;

        devDependencies = with pkgs; [
          curl
          jq
          sqlite
          git
          jujutsu
        ];

        # rust versions
        rustToolchain = (pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml).override {
          extensions = [
            "rust-src"
            "clippy"
            "rustfmt"
            "rust-analyzer"
          ];
        };

        rustNativeCommonDeps = with pkgs; [
          pkg-config
        ];

        rustNativeLinuxDeps = with pkgs; [
          dbus
          fontconfig
          fontconfig.dev
          freetype
          freetype.dev
          udev
          udev.dev
          wayland
          wayland.dev
          libx11
          libxcb
          libxkbcommon
          libxkbcommon.dev
          vulkan-loader
        ];

        rustNativeDeps = rustNativeCommonDeps ++ pkgs.lib.optionals isLinux rustNativeLinuxDeps;

        commonPkgConfigPath = pkgs.lib.makeSearchPath "lib/pkgconfig" (
          with pkgs;
          [
            libxkbcommon.dev
          ]
        );

        linuxRuntimeLibraryPath = pkgs.lib.makeLibraryPath (
          rustNativeLinuxDeps ++ [ pkgs.libayatana-appindicator ]
        );

        # if a shell is spawned, grab the right shell for the user and wrap it
        shellWrapper = pkgs.writeShellScript "nix-develop-shell" ''
          exec "''${SHELL}" -i
        '';
      in
      {
        devShells.default = pkgs.mkShell {
          buildInputs = devDependencies ++ rustNativeDeps ++ [ rustToolchain ];

          shell = shellWrapper;

          RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";

          # PKG_CONFIG_PATH = commonPkgConfigPath + pkgs.lib.optionalString isLinux ":${linuxPkgConfigPath}";
          PKG_CONFIG_PATH = commonPkgConfigPath;

          shellHook = ''
            # Add gcc libs for native node modules and runtime libraries
            ${pkgs.lib.optionalString isLinux ''
              export LD_LIBRARY_PATH="${pkgs.stdenv.cc.cc.lib}/lib:${linuxRuntimeLibraryPath}:$LD_LIBRARY_PATH"
            ''}

            # Wayland NVidia support/workaround
            export WEBKIT_DISABLE_DMABUF_RENDERER="1"

            # TLS support for WebKit (needed for HTTPS requests in Tauri webview)
            ${pkgs.lib.optionalString isLinux ''
              export XDG_DATA_DIRS="${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}:$XDG_DATA_DIRS"
              export GIO_MODULE_DIR="${pkgs.glib-networking}/lib/gio/modules"
            ''}

            echo "dev shell: rust version: $(rustc --version)"
          '';
        };
      }
    );
}
