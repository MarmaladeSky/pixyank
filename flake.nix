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
          models = builtins.fetchGit {
            url = "https://github.com/nihui/ncnn-android-ppocrv5.git";
            rev = "a78a045fc530b93c4cb7449c4f8bd8765159a103";
          };
          helper = pkgs.stdenv.mkDerivation {
            name = "pixyank-ppocr";
            dontUnpack = true;
            nativeBuildInputs = [ pkgs.makeWrapper ];
            buildInputs = [
              pkgs.ncnn
              pkgs.opencv
              pkgs.vulkan-headers
            ];
            buildPhase = ''
              modelDir=${models}/app/src/main
              $CXX -std=c++17 -O3 -I${pkgs.ncnn}/include/ncnn \
                -I${lib.getDev pkgs.opencv}/include/opencv4 -I"$modelDir/jni" \
                -DMODELS=\"$out/share/pixyank\" ${./scripts/ppocr.cpp} \
                -lncnn -lopencv_imgproc -lopencv_core -o pixyank-ppocr
            '';
            doInstallCheck = true;
            installCheckPhase = ''
              # Exercise both model graphs without requiring a GPU in the build sandbox.
              head -c $((160 * 48 * 4)) /dev/zero | PIXYANK_NCNN_CPU=1 PIXYANK_CHECK_MODELS=1 \
                "$out/bin/pixyank-ppocr" 160 48
            '';
            installPhase = ''
              install -Dm755 pixyank-ppocr "$out/bin/pixyank-ppocr"
              wrapProgram "$out/bin/pixyank-ppocr" --prefix LD_LIBRARY_PATH : "${
                lib.makeLibraryPath [ pkgs.vulkan-loader ]
              }"
              mkdir -p "$out/share/pixyank"
              cp "$modelDir"/assets/PP_OCRv5_mobile_{det,rec}.ncnn.{param,bin} "$out/share/pixyank/"
            '';
          };
        in
        {
          inherit pkgs tesseract;
          tools = {
            PIXYANK_GRIM = "${pkgs.grim}/bin/grim";
            PIXYANK_XCLIP = "${pkgs.xclip}/bin/xclip";
            PIXYANK_WL_COPY = "${pkgs.wl-clipboard}/bin/wl-copy";
            PIXYANK_NCNN = "${helper}/bin/pixyank-ppocr";
            PIXYANK_TESSERACT = lib.getExe tesseract;
          };
        }
      );
    in
    {
      packages = forEachSystem (
        system:
        let
          inherit (perSystem.${system}) pkgs tools;
        in
        {
          vulkan = self.packages.${system}.pixyank;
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

            # Embed the executable paths so desktop shortcuts need no shell setup.
            inherit (tools)
              PIXYANK_NCNN
              PIXYANK_TESSERACT
              PIXYANK_GRIM
              PIXYANK_XCLIP
              PIXYANK_WL_COPY
              ;
            preCheck = "export PIXYANK_NCNN_CPU=1";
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
        vulkan = self.apps.${system}.default;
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
          inherit (perSystem.${system}) pkgs tesseract tools;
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
            inherit (tools)
              PIXYANK_NCNN
              PIXYANK_TESSERACT
              PIXYANK_GRIM
              PIXYANK_XCLIP
              PIXYANK_WL_COPY
              ;
          };
        }
      );
    };
}
