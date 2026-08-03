{
  description = "dhall-rust development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

    flake-parts.url = "github:hercules-ci/flake-parts";

    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    devshell = {
      url = "github:numtide/devshell";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = inputs@{ flake-parts, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [
        inputs.devshell.flakeModule
      ];

      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];

      perSystem = { system, pkgs, ... }:
        let
          fenixPkgs = inputs.fenix.packages.${system};
          toolchain = fenixPkgs.combine [
            fenixPkgs.latest.rustc
            fenixPkgs.latest.cargo
            fenixPkgs.latest.clippy
            fenixPkgs.latest.rustfmt
            fenixPkgs.latest.rust-analyzer
            fenixPkgs.latest.rust-src
            fenixPkgs.targets.wasm32-unknown-unknown.latest.rust-std
          ];
        in
        {
          devshells.default = {
            name = "dhall-rust";

            packages = [
              toolchain
            ];

            env = [
              {
                name = "RUST_SRC_PATH";
                value = "${toolchain}/lib/rustlib/src/rust/library";
              }
            ];

            commands = [
              {
                name = "build";
                help = "Build the workspace";
                command = "cargo build $@";
              }
              {
                name = "test";
                help = "Run workspace tests";
                command = "cargo test --workspace $@";
              }
            ];
          };
        };
    };
}
