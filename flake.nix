# SPDX-License-Identifier: GPL-3.0-or-later

{
  description = "pixyank — inspect text on X11 and Wayland desktops";

  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

  outputs =
    { nixpkgs, ... }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      manifest = (lib.importTOML ./Cargo.toml).package;
      extension = (lib.importJSON ./gnome/metadata.json).uuid;

      builds = lib.genAttrs systems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          tesseract = pkgs.tesseract.override { enableLanguages = [ "eng" ]; };
          models = pkgs.fetchFromGitHub {
            owner = "nihui";
            repo = "ncnn-android-ppocrv5";
            rev = "a78a045fc530b93c4cb7449c4f8bd8765159a103";
            hash = "sha256-I7m8I0CYQC22TA1Y474feL8AqClYZ0kmLrA8J+MreFo=";
          };

          helper = pkgs.stdenv.mkDerivation {
            name = "pixyank-ppocr";
            meta.license = lib.licenses.gpl3Plus;
            dontUnpack = true;
            nativeBuildInputs = [ pkgs.makeWrapper ];
            buildInputs = with pkgs; [
              ncnn
              opencv
              vulkan-headers
            ];
            buildPhase = ''
              runHook preBuild
              modelDir=${models}/app/src/main
              "$CXX" -std=c++17 -O3 -I${lib.getDev pkgs.ncnn}/include/ncnn \
                -I${lib.getDev pkgs.opencv}/include/opencv4 -I"$modelDir/jni" \
                -DMODELS=\"$out/share/pixyank\" ${./scripts/ppocr.cpp} \
                -lncnn -lopencv_imgproc -lopencv_core -o pixyank-ppocr
              runHook postBuild
            '';
            installPhase = ''
              runHook preInstall
              install -Dm755 pixyank-ppocr "$out/bin/pixyank-ppocr"
              wrapProgram "$out/bin/pixyank-ppocr" \
                --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath [ pkgs.vulkan-loader ]}"
              install -Dm644 "$modelDir"/assets/PP_OCRv5_mobile_{det,rec}.ncnn.{param,bin} \
                -t "$out/share/pixyank"
              install -Dm644 ${./LICENSE} "$out/share/licenses/pixyank-ppocr/LICENSE"
              install -Dm644 ${./licenses/ocr}/* -t "$out/share/licenses/pixyank-ppocr/ocr"
              runHook postInstall
            '';
          };

          tools = {
            PIXYANK_GRIM = lib.getExe pkgs.grim;
            PIXYANK_XCLIP = lib.getExe pkgs.xclip;
            PIXYANK_WL_COPY = lib.getExe' pkgs.wl-clipboard "wl-copy";
            PIXYANK_NCNN = lib.getExe' helper "pixyank-ppocr";
            PIXYANK_TESSERACT = lib.getExe tesseract;
          };

          pixyank = pkgs.rustPlatform.buildRustPackage {
            pname = manifest.name;
            inherit (manifest) version;
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./LICENSE
                ./licenses
                ./gnome
                ./src
                ./tests
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;
            env = tools;
            checkFlags = [ "--include-ignored" ];
            postInstall = ''
              install -Dm644 gnome/{metadata.json,extension.js} LICENSE -t "$out/share/gnome-shell/extensions/${extension}"
              install -Dm644 LICENSE licenses/Hack.txt -t "$out/share/licenses/pixyank"
              install -Dm644 licenses/ocr/* -t "$out/share/licenses/pixyank/ocr"
            '';

            doInstallCheck = true;
            installCheckPhase = ''
              runHook preInstallCheck
              env -i "$out/bin/pixyank" --help | grep -q 'Usage: pixyank'
              cmp LICENSE "$out/share/gnome-shell/extensions/${extension}/LICENSE"
              cmp licenses/Hack.txt "$out/share/licenses/pixyank/Hack.txt"
              for dir in "$out/share/licenses/pixyank" "${helper}/share/licenses/pixyank-ppocr"; do
                cmp LICENSE "$dir/LICENSE"
                for notice in licenses/ocr/*; do
                  cmp "$notice" "$dir/ocr/$(basename "$notice")"
                done
              done
              for tool in "$PIXYANK_GRIM" "$PIXYANK_XCLIP" "$PIXYANK_WL_COPY" "$PIXYANK_NCNN" "$PIXYANK_TESSERACT"; do
                test -x "$tool"
              done
              runHook postInstallCheck
            '';
            meta = {
              description = "Inspect text on X11 and Wayland desktops";
              license = lib.licenses.gpl3Plus;
              mainProgram = manifest.name;
              platforms = systems;
            };
          };
        in
        {
          inherit pixyank;
          shell = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              tesseract
            ];
            env = tools;
          };
        }
      );
      forEachSystem = f: lib.mapAttrs (_: f) builds;
    in
    {
      packages = forEachSystem (
        { pixyank, ... }: {
          inherit pixyank;
          default = pixyank;
        }
      );
      apps = forEachSystem (
        { pixyank, ... }: {
          default = {
            type = "app";
            program = lib.getExe pixyank;
            meta.description = pixyank.meta.description;
          };
        }
      );
      checks = forEachSystem ({ pixyank, ... }: { inherit pixyank; });
      devShells = forEachSystem ({ shell, ... }: { default = shell; });
    };
}
