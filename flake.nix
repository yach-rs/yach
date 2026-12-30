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
          ffmpeg-headless
          imagemagick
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
          alsa-lib
          alsa-lib.dev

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

        devShells.${if system == "x86_64-linux" then "linux-packaging" else null} =
          let
            appImageRuntime = pkgs.fetchurl {
              url = "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64";
              sha256 = "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d";
            };
          in
          pkgs.mkShell {
            buildInputs = with pkgs; [
              desktop-file-utils
              imagemagick
              dpkg
              flatpak
              git
              ostree
              rpm
              squashfsTools
            ];

            YACH_APPIMAGE_RUNTIME = appImageRuntime;

            shellHook = ''
              echo "yach linux packaging shell"
            '';
          };

        devShells.${if pkgs.stdenv.hostPlatform.isDarwin then "macos-packaging" else null} =
          pkgs.mkShellNoCC
            {
              buildInputs = [
                rustToolchain
                pkgs.git
              ];

              # Use Apple's SDK and compiler without Nix's linker wrapper and rpaths.
              CC = "/usr/bin/clang";
              CXX = "/usr/bin/clang++";
              CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER = "/usr/bin/clang";
            };

        devShells.${if pkgs.stdenv.hostPlatform.isDarwin then "ios" else null} = pkgs.mkShellNoCC {
          buildInputs = [
            (rustToolchain.override { targets = [ "aarch64-apple-ios" ]; })
            pkgs.xcodegen
          ];
        };

        devShells.android =
          let
            androidEnv = pkgs.androidenv.override { licenseAccepted = true; };

            androidPackages = androidEnv.composeAndroidPackages {
              includeNDK = true;
              includeCmake = false;

              # AGP 9.2 uses Build Tools 36.0.0 with the API 37 platform.
              platformVersions = [ "37" ];
              buildToolsVersions = [ "36.0.0" ];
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
              pkgs.gradle_9
              pkgs.android-tools
            ];

            JAVA_HOME = "${pkgs.jdk17}";
            ANDROID_HOME = sdkRoot;
            ANDROID_SDK_ROOT = sdkRoot;
            ANDROID_JAR = "${sdkRoot}/platforms/android-37.0/android.jar";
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

        packages =
          pkgs.lib.optionalAttrs
            (builtins.elem system [
              "x86_64-linux"
              "aarch64-darwin"
            ])
            {
              default = self.packages.${system}.yach;
              yach =
                (pkgs.makeRustPlatform {
                  cargo = rustToolchain;
                  rustc = rustToolchain;
                }).buildRustPackage
                  (finalAttrs: {
                    pname = "yach";
                    inherit ((fromTOML (builtins.readFile ./Cargo.toml)).workspace.package) version;
                    src = self.outPath;
                    doCheck = false;

                    nativeBuildInputs =
                      with pkgs;
                      [
                        pkg-config
                        cmake
                      ]
                      ++ lib.optionals isLinux [ makeWrapper ]
                      ++ lib.optionals (!isLinux) [
                        imagemagick
                        libicns
                      ];
                    buildInputs = pkgs.lib.optionals isLinux linuxOnlyDependencies;

                    cargoLock = {
                      lockFile = ./Cargo.lock;
                      allowBuiltinFetchGit = true;
                    };
                    cargoBuildFlags = [
                      "--package=poseidon"
                      "--bin=yach"
                    ];

                    # Keep Cargo's bundled native dependencies, as in the release builds.
                    dontCargoUseSystemLibs = true;

                    # gpui_platform_apple's build script reads gpui's sources from a sibling `../gpui`,
                    # else asks `cargo metadata`, which cannot resolve inside the vendor directory.
                    # The Cargo post-patch hook unsets cargoDepsCopy after validating the lockfile.
                    prePatch = pkgs.lib.optionalString (!isLinux) ''
                      mkdir "''${cargoDepsCopy:?Cargo vendor directory not set}/gpui"
                      ln -s ../gpui-${
                        pkgs.lib.removePrefix "=" (fromTOML (builtins.readFile ./Cargo.toml)).workspace.dependencies.gpui.version
                      }/src "$cargoDepsCopy/gpui/src"
                    '';

                    postInstall =
                      if isLinux then
                        ''
                          install -Dm644 pkg/poseidon/packaging/linux/desktop/me.yach.desktop \
                            "$out/share/applications/me.yach.desktop"

                          install -Dm644 pkg/content/logos/yach_mark_dark.svg \
                            "$out/share/icons/hicolor/scalable/apps/me.yach.svg"

                          wrapProgram "$out/bin/yach" \
                            --prefix LD_LIBRARY_PATH : ${linuxLibraryPah} \
                            --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.git ]}
                        ''
                      else
                        ''
                          YACH_PACKAGE_VERSION=${finalAttrs.version} \
                            bash pkg/poseidon/packaging/macos/desktop/package-desktop.sh \
                              --app-only "$out/Applications" "$out/bin/yach"
                          rm "$out/bin/yach"
                          ln -s ../Applications/Yach.app/Contents/MacOS/yach "$out/bin/yach"
                        '';

                    meta = {
                      mainProgram = "yach";
                      description = "The loop orchestrator for those who craft code";
                      longDescription = ''
                        Keep the coding agents you already trust—works with any harness that speaks
                        ACP. Run reusable workflows, clean stage context, and reviewable changes on
                        your own machines, with no cloud or accounts.
                      '';
                      homepage = "https://yach.fun";
                      license = pkgs.lib.licenses.asl20;
                      platforms = [
                        "x86_64-linux"
                        "aarch64-darwin"
                      ];
                    };
                  });
            };
      }
    );
}
