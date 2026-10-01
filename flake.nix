{
  description = "raptop — a terminal system monitor for Linux, inspired by btop, htop and glances";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
    }:
    let
      # raptop reads /proc, /sys and cgroup v2: Linux only.
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (
            import nixpkgs {
              inherit system;
              overlays = [ rust-overlay.overlays.default ];
            }
          )
        );

      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      version = cargoToml.workspace.package.version;

      # Only what the build needs, so editing docs or nix files does not
      # rebuild the package.
      src =
        let
          fs = nixpkgs.lib.fileset;
        in
        fs.toSource {
          root = ./.;
          fileset = fs.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./rustfmt.toml
            ./src
            ./crates
          ];
        };

      # Everything a cargo-driven derivation of this workspace shares.
      commonArgs = {
        pname = "raptop";
        inherit version src;
        cargoLock.lockFile = ./Cargo.lock;
      };

      raptopFor =
        pkgs:
        pkgs.rustPlatform.buildRustPackage (
          commonArgs
          // {
            nativeBuildInputs = [
              pkgs.installShellFiles
              pkgs.cargo-nextest
            ];
            useNextest = true;
            # Run every crate's tests, not only the binary's.
            cargoTestFlags = [ "--workspace" ];

            # Man page and completions come from the binary itself.
            postInstall = pkgs.lib.optionalString (pkgs.stdenv.buildPlatform.canExecute pkgs.stdenv.hostPlatform) ''
              $out/bin/raptop --generate-man > raptop.1
              installManPage raptop.1
              installShellCompletion --cmd raptop \
                --bash <($out/bin/raptop --generate-completions bash) \
                --fish <($out/bin/raptop --generate-completions fish) \
                --zsh <($out/bin/raptop --generate-completions zsh)
            '';

            meta = {
              description = cargoToml.workspace.package.description;
              homepage = "https://github.com/devfbe/raptop";
              license = pkgs.lib.licenses.mit;
              mainProgram = "raptop";
              platforms = pkgs.lib.platforms.linux;
            };
          }
        );
    in
    {
      packages = forAllSystems (pkgs: rec {
        raptop = raptopFor pkgs;
        default = raptop;
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/raptop";
          meta.description = "Run raptop";
        };
      });

      checks = forAllSystems (pkgs: {
        # Builds and runs the test suite.
        package = self.packages.${pkgs.stdenv.hostPlatform.system}.default;

        clippy = pkgs.rustPlatform.buildRustPackage (
          commonArgs
          // {
            pname = "raptop-clippy";
            nativeBuildInputs = [ pkgs.clippy ];
            buildPhase = ''
              runHook preBuild
              cargo clippy --workspace --all-targets --offline -- -D warnings
              runHook postBuild
            '';
            doCheck = false;
            installPhase = "touch $out";
          }
        );

        fmt =
          pkgs.runCommand "raptop-fmt"
            {
              nativeBuildInputs = [
                pkgs.cargo
                pkgs.rustfmt
              ];
            }
            ''
              cd ${src}
              cargo fmt --all --check
              touch $out
            '';
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);

      devShells = forAllSystems (
        pkgs:
        let
          muslTarget = "${pkgs.stdenv.hostPlatform.uname.processor}-unknown-linux-musl";
          rustToolchain = pkgs.rust-bin.stable.latest.default.override {
            extensions = [
              "rust-src"
              "rust-analyzer"
              "clippy"
            ];
            targets = [ muslTarget ];
          };
        in
        {
          default = pkgs.mkShell {
            packages = [
              # Rust toolchain (stable, with the musl target for `just static`)
              rustToolchain

              # musl C compiler / linker for fully static binaries
              pkgs.pkgsStatic.stdenv.cc

              # Cargo extensions
              pkgs.cargo-nextest # test runner
              pkgs.cargo-insta # snapshot review (`cargo insta review`)
              pkgs.cargo-audit # security advisories
              pkgs.cargo-outdated # outdated dependencies
              pkgs.cargo-expand # macro expansion viewer
              pkgs.cargo-watch # re-run on file changes
              pkgs.bacon # background checker

              # Nix tooling
              pkgs.nixd
              pkgs.nixfmt

              # General
              pkgs.just # command runner
              pkgs.lldb # debugger
            ];

            RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";
          };
        }
      );
    };
}
