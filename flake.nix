{
  description = "Rust development environment";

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
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };

      rustToolchain = pkgs.rust-bin.stable.latest.default.override {
        extensions = [
          "rust-src"
          "rust-analyzer"
          "clippy"
        ];
        targets = [
          "x86_64-unknown-linux-musl"
        ];
      };
    in
    {
      packages.${system}.default = pkgs.rustPlatform.buildRustPackage {
        pname = "raptop";
        version = "0.1.0";
        src = self;
        cargoLock.lockFile = ./Cargo.lock;
        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = [ pkgs.openssl ];
      };

      apps.${system}.default = {
        type = "app";
        program = "${self.packages.${system}.default}/bin/raptop";
      };

      devShells.${system}.default = pkgs.mkShell {
        buildInputs = [
          # Rust toolchain
          rustToolchain

          # Build dependencies
          pkgs.pkg-config
          pkgs.openssl

          # Static linking (musl)
          pkgs.pkgsStatic.stdenv.cc # musl-based C compiler for static linking

          # Cargo extensions
          pkgs.cargo-watch # auto-rebuild on file changes
          pkgs.cargo-nextest # better test runner
          pkgs.cargo-expand # macro expansion viewer
          pkgs.cargo-audit # security vulnerability checker
          pkgs.cargo-outdated # check for outdated deps
          pkgs.bacon # background code checker (like cargo-watch but better TUI)

          # LSP for nix files
          pkgs.nixd
          pkgs.nixfmt

          # General dev tools
          pkgs.just # command runner (make replacement)
          pkgs.lldb # debugger
        ];

        shellHook = ''
          echo "Rust devshell active"
          echo "  rustc:          $(rustc --version)"
          echo "  cargo:          $(cargo --version)"
          echo "  rust-analyzer:  $(rust-analyzer --version)"
          echo "  clippy:         $(cargo clippy --version)"
          echo "  bacon:          $(bacon --version)"
          echo "  cargo-nextest:  $(cargo nextest --version 2>&1 | head -1)"
        '';

        RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";
      };
    };
}
