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
          slint-lsp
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

        allOsDependencies = with pkgs; [
          pkg-config
        ];

        linuxOnlyDependencies = with pkgs; [
          # bus
          dbus

          # graphics
          libx11
          libxcb
          wayland
          wayland.dev
          vulkan-loader

          # keyboard
          libxkbcommon
          libxkbcommon.dev

          # usb
          udev
          udev.dev

          # fonts
          fontconfig
          fontconfig.dev
          freetype
          freetype.dev

          # notifications
          libayatana-appindicator
        ];

        nativeDependencies = allOsDependencies ++ pkgs.lib.optionals isLinux linuxOnlyDependencies;

        linuxLibraryPah = pkgs.lib.makeLibraryPath linuxOnlyDependencies;

        shellWrapper = pkgs.writeShellScript "nix-develop-shell" ''
          exec "''${SHELL}" -i
        '';
      in
      {
        devShells.default = pkgs.mkShell {
          buildInputs = devDependencies ++ nativeDependencies ++ [ rustToolchain ];

          shell = shellWrapper;

          RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";

          shellHook = ''
            # Wayland nvidia support
            export WEBKIT_DISABLE_DMABUF_RENDERER="1"

            # OS level env vars
            ${pkgs.lib.optionalString isLinux ''
              export XDG_DATA_DIRS="${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}:$XDG_DATA_DIRS"
              export GIO_MODULE_DIR="${pkgs.glib-networking}/lib/gio/modules"
            ''}

            # Linux packaging libs
            ${pkgs.lib.optionalString isLinux ''
              export LD_LIBRARY_PATH="${pkgs.stdenv.cc.cc.lib}/lib:${linuxLibraryPah}:$LD_LIBRARY_PATH"
            ''}

            echo "yach dev shell: rust version: $(rustc --version)"
          '';
        };

        devShells.android =
          let
            androidEnv = pkgs.androidenv.override { licenseAccepted = true; };

            androidPackages = androidEnv.composeAndroidPackages {
              includeNDK = true;
              includeCmake = false;

              # AGP 8.9.2 in pkg/poseidon/packaging/linux/android/build.gradle.kts requires 35.0.0.
              platformVersions = [ "35" ];
              buildToolsVersions = [ "35.0.0" ];
            };

            sdkRoot = "${androidPackages.androidsdk}/libexec/android-sdk";

            androidRust = (pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml).override {
              targets = [ "aarch64-linux-android" ];
            };
          in
          pkgs.mkShell {
            buildInputs = [
              androidRust
              pkgs.jdk17
              pkgs.cargo-ndk
              pkgs.gradle
              pkgs.android-tools
            ];

            JAVA_HOME = "${pkgs.jdk17}";
            ANDROID_HOME = sdkRoot;
            ANDROID_SDK_ROOT = sdkRoot;
            ANDROID_JAR = "${sdkRoot}/platforms/android-35/android.jar";
            ANDROID_NDK_HOME = "${sdkRoot}/ndk/${androidPackages.ndk-bundle.version}";
            GRADLE_OPTS = "-Dorg.gradle.project.android.aapt2FromMavenOverride=${sdkRoot}/build-tools/${(builtins.head androidPackages.build-tools).version}/aapt2 \"-Dorg.gradle.jvmargs=-Xmx4g -XX:-HeapDumpOnOutOfMemoryError\"";

            shellHook = ''
              echo
              echo "yach's android build shell"
              echo
              echo "$($ANDROID_HOME/platform-tools/adb --version && gradle --version && adb --version)"
              echo
            '';
          };
      }
    );
}
