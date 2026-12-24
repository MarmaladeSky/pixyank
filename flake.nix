{
  description = "pixyank — inspect text on X11 and Wayland desktops";

  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forEachSystem = lib.genAttrs systems;
      manifest = (lib.importTOML ./Cargo.toml).package;
      perSystem = forEachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          tesseract = pkgs.tesseract.override { enableLanguages = [ "eng" ]; };
        in
        {
          inherit pkgs tesseract;
          engine = lib.getExe tesseract;
        }
      );
    in
    {
      packages = forEachSystem (
        system:
        let
          inherit (perSystem.${system}) pkgs engine;
        in
        {
          default = self.packages.${system}.pixyank;
          pixyank = pkgs.rustPlatform.buildRustPackage {
            pname = manifest.name;
            inherit (manifest) version;
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./LICENSE-Hack.txt
                ./gnome
                ./src
                ./tests
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;

            # The embedded store path keeps the engine and its model in the runtime closure.
            PIXYANK_TESSERACT = engine;
            checkFlags = [ "--include-ignored" ];

            postInstall = ''
              install -Dm644 gnome/{metadata.json,extension.js} -t "$out/share/gnome-shell/extensions/windows@pixyank.local"
              install -Dm644 LICENSE-Hack.txt "$out/share/licenses/pixyank/Hack.txt"
            '';

            meta = {
              description = "Inspect text on X11 and Wayland desktops";
              mainProgram = manifest.name;
              platforms = systems;
            };
          };
        }
      );

      apps = forEachSystem (system: {
        default = {
          type = "app";
          program = lib.getExe self.packages.${system}.default;
          meta.description = self.packages.${system}.default.meta.description;
        };
      });

      checks = forEachSystem (system: {
        inherit (self.packages.${system}) pixyank;
      });

      devShells = forEachSystem (
        system:
        let
          inherit (perSystem.${system}) pkgs tesseract engine;
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              tesseract
            ];
            PIXYANK_TESSERACT = engine;
          };
        }
      );
    };
}
